// Copyright 2023 System76 <info@system76.com>
// SPDX-License-Identifier: GPL-3.0-only

use std::cmp;
use std::sync::Arc;

use cosmic::{
    Apply, Element, cosmic_theme,
    iced::{
        Alignment, Color, Length, Size,
        core::text::{Ellipsize, EllipsizeHeightLimit},
    },
    theme, widget,
};
use rayon::prelude::*;

use crate::app_info::{AppInfo, AppProvide, AppUrl};
use crate::backend::{BackendName, Package};
use crate::config::AppTheme;
use crate::explore::ExplorePage;
use crate::fl;
use crate::icon_cache::icon_cache_handle;
use crate::localize::LANGUAGE_SORTER;
use crate::nav::NavPage;
use crate::operation::OperationKind;
use crate::search::{GridMetrics, SearchResult};
use crate::{
    App, AppEntry, ContextPage, DialogPage, ICON_SIZE_DETAILS, ICON_SIZE_PACKAGE, MAX_RESULTS,
    Message, SelectedSource, SourceKind,
};
use crate::{CARD_TEXT_WIDTH, app_id::AppId};

pub fn format_downloads(x: u64) -> String {
    for &(threshold, suffix) in &[
        (1_000_000_000, " B"),
        (100_000_000, "00 M"),
        (10_000_000, "0 M"),
        (1_000_000, " M"),
        (100_000, "00 K"),
        (10_000, "0 K"),
        (1_000, " K"),
    ] {
        if x > threshold {
            return format!("{}{}", x / threshold, suffix);
        }
    }
    format!("{}", x)
}

pub fn card_tags<'a>(info: &'a AppInfo, spacing: &cosmic_theme::Spacing) -> Element<'a, Message> {
    let mut tags = Vec::with_capacity(3);
    if info.monthly_downloads > 0 {
        tags.push(
            widget::row::with_children(vec![
                widget::icon::from_name("folder-download-symbolic").into(),
                widget::text::caption(format_downloads(info.monthly_downloads))
                    .ellipsize(Ellipsize::End(EllipsizeHeightLimit::Lines(1)))
                    .into(),
            ])
            .align_y(Alignment::Center)
            .spacing(spacing.space_xxxs)
            .into(),
        );
    }
    if !info.developer_name.is_empty() {
        if !tags.is_empty() {
            tags.push(widget::divider::vertical::default().into());
        }
        tags.push(
            widget::row::with_children(vec![
                widget::icon::from_name("system-users-symbolic").into(),
                widget::text::caption(&info.developer_name)
                    .ellipsize(Ellipsize::End(EllipsizeHeightLimit::Lines(1)))
                    .into(),
            ])
            .align_y(Alignment::Center)
            .spacing(spacing.space_xxxs)
            .into(),
        );
    }
    widget::row::with_children(tags)
        .align_y(Alignment::Center)
        .height(17)
        .spacing(spacing.space_xs)
        .into()
}

pub fn package_card_view<'a>(
    info: &'a AppInfo,
    icon_opt: Option<&'a widget::icon::Handle>,
    controls: Vec<Element<'a, Message>>,
    spacing: &cosmic_theme::Spacing,
    width: usize,
) -> Element<'a, Message> {
    let height = 21.0 + 21.0 + spacing.space_xs as f32 + 32.0 + 2.0 * spacing.space_xxs as f32;
    let column = widget::column::with_children([
        widget::column::with_children([
            widget::text::heading(&info.name)
                .ellipsize(Ellipsize::End(EllipsizeHeightLimit::Lines(1)))
                .height(21.0)
                .into(),
            widget::text::body(&info.summary)
                .ellipsize(Ellipsize::End(EllipsizeHeightLimit::Lines(1)))
                .height(21.0)
                .into(),
        ])
        .into(),
        widget::space::vertical()
            .height(Length::Fixed(spacing.space_xs.into()))
            .into(),
        widget::row::with_children(controls)
            .height(32.0)
            .spacing(spacing.space_xxs)
            .into(),
    ]);

    let icon: Element<_> = match icon_opt {
        Some(icon) => widget::icon::icon(icon.clone())
            .content_fit(cosmic::iced::ContentFit::Contain)
            .size(ICON_SIZE_PACKAGE)
            .into(),
        None => widget::space()
            .width(ICON_SIZE_PACKAGE)
            .height(ICON_SIZE_PACKAGE)
            .into(),
    };

    widget::row::with_capacity(2)
        .push(
            widget::container(icon)
                .padding(spacing.space_xxs)
                .class(theme::Container::Card),
        )
        .push(column)
        .align_y(Alignment::Center)
        .spacing(spacing.space_xs)
        .apply(widget::container)
        .align_y(Alignment::Center)
        .width(width as f32)
        .height(height)
        .padding([spacing.space_xxs, spacing.space_s])
        .into()
}

impl Package {
    pub fn grid_metrics(spacing: &cosmic_theme::Spacing, width: usize) -> GridMetrics {
        GridMetrics::new(
            width,
            (ICON_SIZE_PACKAGE + spacing.space_xs + CARD_TEXT_WIDTH + 2 * spacing.space_s) as usize,
            spacing.space_xxs,
        )
    }

    pub fn card_view<'a>(
        &'a self,
        controls: Vec<Element<'a, Message>>,
        spacing: &cosmic_theme::Spacing,
        width: usize,
    ) -> Element<'a, Message> {
        package_card_view(&self.info, Some(&self.icon), controls, spacing, width)
    }
}

impl App {
    fn loading_indicator(&self, text: &str) -> Element<'_, Message> {
        widget::column::with_capacity(2)
            .push(widget::indeterminate_circular())
            .push(widget::text(text.to_string()))
            .spacing(theme::spacing().space_s)
            .align_x(Alignment::Center)
            .apply(widget::container)
            .center(Length::Fill)
            .into()
    }

    fn has_category_results_for_page(&self, nav_page: NavPage) -> bool {
        self.category_results
            .as_ref()
            .is_some_and(|(cats, results)| {
                !results.is_empty()
                    && nav_page
                        .categories()
                        .is_some_and(|page_cats| std::ptr::eq(*cats, page_cats))
            })
    }

    fn selected_buttons(
        &self,
        selected_backend_name: BackendName,
        selected_id: &AppId,
        selected_info: &Arc<AppInfo>,
        view_more_menu: bool,
        addon: bool,
    ) -> Vec<Element<'_, Message>> {
        //TODO: more efficient checks
        let mut waiting_refresh = false;
        for (backend_name, source_id, package_id) in self
            .waiting_installed
            .iter()
            .chain(self.waiting_updates.iter())
        {
            if *backend_name == selected_backend_name
                && source_id == &selected_info.source_id
                && package_id == selected_id
            {
                waiting_refresh = true;
                break;
            }
        }
        let installed = self.installed_package(selected_backend_name, selected_id, selected_info);
        let applet_provide = AppProvide::Id("com.system76.CosmicApplet".to_string());
        let theme_provide = AppProvide::Id("com.system76.CosmicThemeBundle".to_string());
        let mut update_opt = None;
        if let Some(updates) = &self.updates {
            for (backend_name, package) in updates {
                if *backend_name == selected_backend_name
                    && package.info.source_id == selected_info.source_id
                    && &package.id == selected_id
                {
                    update_opt = Some(Message::Operation(
                        OperationKind::Update,
                        *backend_name,
                        package.id.clone(),
                        package.info.clone(),
                    ));
                    break;
                }
            }
        }
        let mut progress_opt = None;
        for (_id, (op, progress)) in self.pending_operations.iter() {
            if op.backend_name == selected_backend_name
                && op
                    .infos
                    .iter()
                    .any(|info| info.source_id == selected_info.source_id)
                && op
                    .package_ids
                    .iter()
                    .any(|package_id| package_id == selected_id)
            {
                progress_opt = Some(*progress);
                break;
            }
        }

        let mut buttons = Vec::with_capacity(2);
        if let Some(progress) = progress_opt {
            //TODO: get height from theme?
            buttons.push(
                widget::determinate_linear(progress)
                    .width(Length::Fill)
                    .girth(Length::Fixed(4.0))
                    .into(),
            )
        } else if waiting_refresh {
            // Do not show buttons while waiting for refresh
        } else if let Some(package) = installed {
            let view_more_button = if selected_info.provides.contains(&theme_provide) {
                //TODO: store the ID of the active theme somewhere!
                let theme = theme::active();
                let cosmic = theme.cosmic();
                if package.extra.get("bundle_name") != Some(&cosmic.name) {
                    buttons.push(
                        widget::button::suggested(fl!("apply"))
                            .on_press(Message::ConstellationApply(selected_id.clone()))
                            .into(),
                    );
                }

                if buttons.is_empty() {
                    buttons.push(
                        widget::button::suggested(fl!("show-in-settings"))
                            .on_press(Message::OpenDesktopId(
                                "com.system76.CosmicSettings.Appearance.desktop".to_string(),
                                Default::default(),
                            ))
                            .into(),
                    );
                    None
                } else if view_more_menu {
                    //TODO: this is from cosmic-settings, and should be cleaned up and put into libcosmic
                    fn popup_button(message: Message, text: String) -> Element<'static, Message> {
                        let spacing = cosmic::theme::spacing();
                        widget::text::body(text)
                            .align_y(Alignment::Center)
                            .apply(widget::button::custom)
                            .padding([spacing.space_xxxs, spacing.space_xs])
                            .width(Length::Fill)
                            .class(cosmic::theme::Button::MenuItem)
                            .on_press(message)
                            .into()
                    }
                    Some(
                        widget::popover(
                            widget::button::icon(widget::icon::from_name("view-more-symbolic"))
                                .on_press(Message::SelectedViewMoreMenu(false)),
                        )
                        .position(widget::popover::Position::Bottom)
                        .on_close(Message::SelectedViewMoreMenu(false))
                        .popup(
                            widget::column::with_capacity(1)
                                .push(popup_button(
                                    Message::OpenDesktopId(
                                        "com.system76.CosmicSettings.Appearance.desktop"
                                            .to_string(),
                                        Default::default(),
                                    ),
                                    fl!("show-in-settings"),
                                ))
                                .width(Length::Fixed(200.0))
                                .apply(widget::container)
                                .padding(theme::spacing().space_xxs)
                                .class(theme::Container::Dropdown),
                        )
                        .into(),
                    )
                } else {
                    Some(
                        widget::button::icon(widget::icon::from_name("view-more-symbolic"))
                            .on_press(Message::SelectedViewMoreMenu(true))
                            .into(),
                    )
                }
            } else {
                None
            };
            //TODO: what if there are multiple desktop IDs?
            if let Some(desktop_id) = selected_info.desktop_ids.first() {
                if selected_info.provides.contains(&applet_provide) {
                    buttons.push(
                        widget::button::suggested(fl!("place-on-desktop"))
                            .on_press(Message::DialogPage(DialogPage::Place(selected_id.clone())))
                            .into(),
                    );
                } else {
                    buttons.push(
                        widget::button::suggested(fl!("open"))
                            .on_press(Message::OpenDesktopId(
                                desktop_id.clone(),
                                Default::default(),
                            ))
                            .into(),
                    );
                }
            }
            if let Some(update) = update_opt {
                buttons.push(
                    widget::button::standard(fl!("update"))
                        .on_press(update)
                        .into(),
                );
            }
            if !selected_id.is_system() {
                buttons.push(
                    widget::button::standard(fl!("uninstall"))
                        .on_press(Message::DialogPage(DialogPage::Uninstall(
                            selected_backend_name,
                            selected_id.clone(),
                            selected_info.clone(),
                        )))
                        .into(),
                );
            }
            if let Some(button) = view_more_button {
                buttons.push(button);
            }
        } else {
            buttons.push(
                if addon {
                    widget::button::standard(fl!("install"))
                } else {
                    widget::button::suggested(fl!("install"))
                }
                .on_press(Message::Operation(
                    OperationKind::Install,
                    selected_backend_name,
                    selected_id.clone(),
                    selected_info.clone(),
                ))
                .into(),
            )
        }

        buttons
    }

    pub fn selected_sources(
        &self,
        backend_name: BackendName,
        id: &AppId,
        info: &AppInfo,
    ) -> Vec<SelectedSource> {
        let mut sources = Vec::new();
        match self.apps.get(id) {
            Some(infos) => {
                for AppEntry {
                    backend_name,
                    info,
                    installed,
                } in infos.iter()
                {
                    sources.push(SelectedSource::new(*backend_name, info, *installed));
                }
            }
            None => {
                //TODO: warning?
                let installed = self.installed_package(backend_name, id, info);
                sources.push(SelectedSource::new(backend_name, info, installed.is_some()));
            }
        }
        sources
    }

    pub fn selected_addons(
        &self,
        backend_name: BackendName,
        id: &AppId,
        info: &AppInfo,
    ) -> Vec<(AppId, Arc<AppInfo>)> {
        let mut addons = Vec::new();
        if let Some(backend) = self.backends.get(&backend_name) {
            for appstream_cache in backend.info_caches() {
                if appstream_cache.source_id == info.source_id
                    && let Some(ids) = appstream_cache.addons.get(id)
                {
                    for id in ids {
                        if let Some(info) = appstream_cache.infos.get(id) {
                            addons.push((id.clone(), info.clone()));
                        }
                    }
                }
            }
        }
        addons.par_sort_unstable_by(|a, b| {
            match b.1.monthly_downloads.cmp(&a.1.monthly_downloads) {
                cmp::Ordering::Equal => LANGUAGE_SORTER.compare(&a.1.name, &b.1.name),
                ordering => ordering,
            }
        });
        addons
    }

    pub fn settings(&self) -> Element<'_, Message> {
        let app_theme_selected = match self.config.app_theme {
            AppTheme::Dark => 1,
            AppTheme::Light => 2,
            AppTheme::System => 0,
        };
        widget::settings::view_column(vec![
            widget::settings::section()
                .title(fl!("appearance"))
                .add(
                    widget::settings::item::builder(fl!("theme")).control(widget::dropdown(
                        &self.app_themes,
                        Some(app_theme_selected),
                        move |index| {
                            Message::AppTheme(match index {
                                1 => AppTheme::Dark,
                                2 => AppTheme::Light,
                                _ => AppTheme::System,
                            })
                        },
                    )),
                )
                .into(),
        ])
        .into()
    }

    /// Full-screen overlay showing an enlarged screenshot with prev/next navigation.
    /// `dialog()` calls this when `Selected::screenshot_gallery` is set. Reuses the
    /// handles already downloaded into `Selected::screenshot_images`.
    pub fn screenshot_gallery_view(&self) -> Option<Element<'_, Message>> {
        let selected = self.selected_opt.as_ref()?;
        if !selected.screenshot_gallery {
            return None;
        }
        let screenshots = &selected.info.screenshots;
        let screenshot = screenshots.get(selected.screenshot_shown)?;
        let spacing = theme::active().cosmic().spacing;
        let space_m = Length::Fixed(spacing.space_m.into());

        let mut column = widget::column::with_capacity(2).spacing(spacing.space_s);

        // Header row: caption + close button
        {
            let mut row = widget::row::with_capacity(3).align_y(Alignment::Center);
            row = row.push(widget::space::horizontal());
            if !screenshot.caption.is_empty() {
                row = row.push(widget::text::heading(&screenshot.caption));
            }
            row = row.push(widget::space::horizontal());
            row = row.push(
                widget::button::icon(widget::icon::from_name("window-close-symbolic").size(16))
                    .class(theme::Button::Standard)
                    .on_press(Message::ScreenshotGallery(false)),
            );
            column = column.push(row);
        }

        // Navigation + image row: prev button | image | next button
        {
            let has_multiple = screenshots.len() > 1;
            let mut row = widget::row::with_capacity(5).align_y(Alignment::Center);
            row = row.push(widget::space::horizontal().width(space_m));
            if has_multiple {
                row = row.push(
                    widget::button::icon(widget::icon::from_name("go-previous-symbolic").size(16))
                        .padding(spacing.space_xs)
                        .class(theme::Button::Standard)
                        .on_press(Message::ScreenshotGalleryPrev),
                );
            }
            let image_element: Element<'_, Message> =
                if let Some(image) = selected.screenshot_images.get(&selected.screenshot_shown) {
                    // Scale up to fill the available space, preserving aspect ratio
                    widget::container(
                        widget::image(image.clone())
                            .width(Length::Fill)
                            .height(Length::Fill),
                    )
                    .center_x(Length::Fill)
                    .center_y(Length::Fill)
                    .into()
                } else {
                    widget::container(widget::text::body(fl!("loading")))
                        .center_x(Length::Fill)
                        .center_y(Length::Fill)
                        .into()
                };
            row = row.push(image_element);
            if has_multiple {
                row = row.push(
                    widget::button::icon(widget::icon::from_name("go-next-symbolic").size(16))
                        .padding(spacing.space_xs)
                        .class(theme::Button::Standard)
                        .on_press(Message::ScreenshotGalleryNext),
                );
            }
            row = row.push(widget::space::horizontal().width(space_m));
            column = column.push(row.height(Length::Fill));
        }

        Some(
            widget::container(column.padding(spacing.space_m))
                .width(Length::Fill)
                .height(Length::Fill)
                .class(theme::Container::custom(|theme| {
                    let cosmic = theme.cosmic();
                    let mut bg = cosmic.bg_color();
                    bg.alpha = 0.9;
                    widget::container::Style {
                        background: Some(Color::from(bg).into()),
                        ..Default::default()
                    }
                }))
                .into(),
        )
    }

    pub fn view_responsive(&self, size: Size) -> Element<'_, Message> {
        self.size.set(Some(size));
        let spacing = theme::spacing();
        let cosmic_theme::Spacing {
            space_xl,
            space_l,
            space_m,
            space_s,
            space_xs,
            space_xxs,
            space_xxxs,
            ..
        } = spacing;
        let title_padding = [0, space_s];
        let grid_width = (size.width - 2.0 * space_xl as f32).floor().max(0.0) as usize;
        match &self.selected_opt {
            Some(selected) => {
                let mut selected_source = None;
                for (i, source) in selected.sources.iter().enumerate() {
                    if source.backend_name == selected.backend_name
                        && source.source_id == selected.info.source_id
                    {
                        selected_source = Some(i);
                        break;
                    }
                }

                let mut column = widget::column::with_capacity(8)
                    .spacing(space_m)
                    .width(Length::Fill);

                let buttons = self.selected_buttons(
                    selected.backend_name,
                    &selected.id,
                    &selected.info,
                    selected.view_more_menu,
                    false,
                );
                column = column.push(
                    widget::row::with_children([
                        match &selected.icon_opt {
                            Some(icon) => widget::icon::icon(icon.clone())
                                .content_fit(cosmic::iced::ContentFit::Contain)
                                .size(ICON_SIZE_DETAILS)
                                .into(),
                            None => widget::space::horizontal()
                                .width(Length::Fixed(ICON_SIZE_DETAILS as f32))
                                .into(),
                        },
                        widget::column::with_children([
                            widget::text::title2(&selected.info.name).into(),
                            widget::text(&selected.info.summary).into(),
                            widget::space::vertical()
                                .height(Length::Fixed(space_s.into()))
                                .into(),
                            widget::row::with_children(buttons).spacing(space_xs).into(),
                        ])
                        .into(),
                    ])
                    .align_y(Alignment::Center)
                    .spacing(space_m),
                );

                let sources_widget =
                    widget::column::with_children([if selected.sources.len() == 1 {
                        widget::text(selected.sources[0].as_ref()).into()
                    } else {
                        widget::dropdown(
                            &selected.sources,
                            selected_source,
                            Message::SelectedSource,
                        )
                        .into()
                    }])
                    .align_x(Alignment::Center)
                    .width(Length::Fill);
                let developers_widget = widget::column::with_children([
                    if selected.info.developer_name.is_empty() {
                        widget::text::heading(fl!(
                            "app-developers",
                            app = selected.info.name.as_str()
                        ))
                        .center()
                        .into()
                    } else {
                        widget::text::heading(&selected.info.developer_name)
                            .center()
                            .into()
                    },
                    widget::text::body(fl!("developer")).center().into(),
                ])
                .align_x(Alignment::Center)
                .width(Length::Fill);
                let downloads_widget = (selected.info.monthly_downloads > 0).then(|| {
                    widget::column::with_children([
                        widget::text::heading(selected.info.monthly_downloads.to_string())
                            .center()
                            .into(),
                        //TODO: description of what this means?
                        widget::text::body(fl!("monthly-downloads")).center().into(),
                    ])
                    .align_x(Alignment::Center)
                    .width(Length::Fill)
                });
                if grid_width < 416 {
                    let size = 4 + if downloads_widget.is_some() { 3 } else { 0 };
                    let downloads_widget_space = downloads_widget
                        .is_some()
                        .then(widget::divider::horizontal::default);
                    column = column.push(
                        widget::column::with_capacity(size)
                            .push(widget::divider::horizontal::default())
                            .push(sources_widget)
                            .push(widget::divider::horizontal::default())
                            .push(developers_widget)
                            .push(widget::divider::horizontal::default())
                            .push_maybe(downloads_widget)
                            .push_maybe(downloads_widget_space)
                            .spacing(space_xxs),
                    );
                } else {
                    let row_size = 4 + if downloads_widget.is_some() { 2 } else { 0 };
                    let downloads_widget_space = downloads_widget
                        .is_some()
                        .then(|| widget::divider::vertical::default().height(Length::Fixed(32.0)));
                    column = column.push(
                        widget::column::with_children([
                            widget::divider::horizontal::default().into(),
                            widget::row::with_capacity(row_size)
                                .push(sources_widget)
                                .push(
                                    widget::divider::vertical::default()
                                        .height(Length::Fixed(32.0)),
                                )
                                .push(developers_widget)
                                .push_maybe(downloads_widget_space)
                                .push_maybe(downloads_widget)
                                .align_y(Alignment::Center)
                                .into(),
                            widget::divider::horizontal::default().into(),
                        ])
                        .spacing(space_xxs),
                    );
                }
                //TODO: proper image scroller
                if let Some(screenshot) = selected.info.screenshots.get(selected.screenshot_shown) {
                    let image_height = Length::Fixed(320.0);
                    let has_multiple = selected.info.screenshots.len() > 1;
                    let mut row = widget::row::with_capacity(3).align_y(Alignment::Center);
                    if has_multiple {
                        let mut button = widget::button::icon(
                            widget::icon::from_name("go-previous-symbolic").size(16),
                        );
                        let index = selected
                            .screenshot_shown
                            .checked_sub(1)
                            .unwrap_or_else(|| selected.info.screenshots.len().saturating_sub(1));
                        if index != selected.screenshot_shown {
                            button = button.on_press(Message::SelectedScreenshotShown(index));
                        }
                        row = row.push(button);
                    }
                    let image_element = if let Some(image) =
                        selected.screenshot_images.get(&selected.screenshot_shown)
                    {
                        widget::mouse_area(
                            widget::container(widget::image(image.clone()))
                                .center_x(Length::Fill)
                                .center_y(image_height),
                        )
                        .on_press(Message::ScreenshotGallery(true))
                        .into()
                    } else {
                        widget::space::horizontal()
                            .width(Length::Fill)
                            .height(image_height)
                            .into()
                    };
                    row = row.push(
                        widget::column::with_children([
                            image_element,
                            widget::text::caption(&screenshot.caption).center().into(),
                        ])
                        .align_x(Alignment::Center),
                    );
                    if has_multiple {
                        let mut button = widget::button::icon(
                            widget::icon::from_name("go-next-symbolic").size(16),
                        );
                        let index =
                            if selected.screenshot_shown + 1 == selected.info.screenshots.len() {
                                0
                            } else {
                                selected.screenshot_shown + 1
                            };
                        if index != selected.screenshot_shown {
                            button = button.on_press(Message::SelectedScreenshotShown(index));
                        }
                        row = row.push(button);
                    }
                    column = column.push(row);
                }
                column = column.push(widget::text::body(&selected.info.description));

                if !selected.addons.is_empty() {
                    let mut addon_col = widget::column::with_capacity(2).spacing(space_xxxs);
                    addon_col = addon_col.push(widget::text::title4(fl!("addons")));
                    let mut list = widget::list_column::with_capacity(selected.addons.len())
                        .list_item_padding([space_xxs, 0])
                        .style(theme::Container::Transparent);
                    let addon_cnt = selected.addons.len();
                    let take = if selected.addons_view_more {
                        addon_cnt
                    } else {
                        4
                    };
                    for (addon_id, addon_info) in selected.addons.iter().take(take) {
                        let buttons = self.selected_buttons(
                            selected.backend_name,
                            addon_id,
                            addon_info,
                            false,
                            true,
                        );
                        list = list.add(
                            widget::settings::item::builder(&addon_info.name)
                                .description(&addon_info.summary)
                                .control(widget::row::with_children(buttons).spacing(space_xs)),
                        );
                    }
                    if addon_cnt > 4 && !selected.addons_view_more {
                        list = list.add(
                            widget::button::text(fl!("view-more"))
                                .on_press(Message::SelectedAddonsViewMore(true)),
                        );
                    }
                    addon_col = addon_col.push(list);
                    column = column.push(addon_col);
                }

                // Show the first (latest) release only
                if let Some(release) = selected.info.releases.first() {
                    let mut release_col = widget::column::with_capacity(2).spacing(space_xxxs);
                    release_col = release_col.push(widget::text::title4(fl!(
                        "version",
                        version = release.version.as_str()
                    )));
                    if let Some(timestamp) = release.timestamp
                        && let Some(utc) =
                            chrono::DateTime::<chrono::Utc>::from_timestamp(timestamp, 0)
                    {
                        let local = chrono::DateTime::<chrono::Local>::from(utc);
                        release_col = release_col.push(widget::text::body(format!(
                            "{}",
                            local.format("%b %-d, %-Y")
                        )));
                    }
                    if let Some(description) = &release.description {
                        release_col = release_col.push(widget::text::body(description));
                    }
                    column = column.push(release_col);
                }

                if let Some(license) = &selected.info.license_opt {
                    let mut license_col = widget::column::with_capacity(2).spacing(space_xxxs);
                    license_col = license_col.push(widget::text::title4(fl!("licenses")));
                    match spdx::Expression::parse_mode(license, spdx::ParseMode::LAX) {
                        Ok(expr) => {
                            for item in expr.requirements() {
                                match &item.req.license {
                                    spdx::LicenseItem::Spdx { id, .. } => {
                                        license_col =
                                            license_col.push(widget::text::body(id.full_name));
                                    }
                                    spdx::LicenseItem::Other { lic_ref, .. } => {
                                        let mut parts = lic_ref.splitn(2, '=');
                                        parts.next();
                                        if let Some(url) = parts.next() {
                                            license_col = license_col.push(
                                                widget::button::link(fl!("proprietary"))
                                                    .on_press(Message::LaunchUrl(url.to_string()))
                                                    .padding(0),
                                            )
                                        } else {
                                            license_col = license_col
                                                .push(widget::text::body(fl!("proprietary")));
                                        }
                                    }
                                }
                            }
                        }
                        Err(_) => {
                            license_col = license_col.push(widget::text::body(license));
                        }
                    }
                    column = column.push(license_col);
                }

                if !selected.info.urls.is_empty() {
                    let mut url_items = Vec::with_capacity(selected.info.urls.len());
                    for app_url in &selected.info.urls {
                        let (name, url) = match app_url {
                            AppUrl::BugTracker(url) => (fl!("bug-tracker"), url),
                            AppUrl::Contact(url) => (fl!("contact"), url),
                            AppUrl::Donation(url) => (fl!("donation"), url),
                            AppUrl::Faq(url) => (fl!("faq"), url),
                            AppUrl::Help(url) => (fl!("help"), url),
                            AppUrl::Homepage(url) => (fl!("homepage"), url),
                            AppUrl::Translate(url) => (fl!("translate"), url),
                        };
                        url_items.push(
                            widget::button::link(name)
                                .on_press(Message::LaunchUrl(url.to_string()))
                                .padding(0)
                                .into(),
                        );
                    }
                    if grid_width < 416 {
                        column = column
                            .push(widget::column::with_children(url_items).spacing(space_xxxs));
                    } else {
                        column = column.push(
                            widget::row::with_children(url_items)
                                .spacing(space_s)
                                .align_y(Alignment::Center),
                        );
                    }
                }

                column.into()
            }
            None => match &self.search_results {
                Some((input, results)) => {
                    //TODO: paging or dynamic load
                    let results_len = cmp::min(results.len(), MAX_RESULTS);

                    let mut column = widget::column::with_capacity(2)
                        .spacing(space_xxs)
                        .width(Length::Fill);
                    //TODO: back button?
                    if results.is_empty() {
                        column = column.push(widget::text::body(fl!(
                            "no-results",
                            search = input.as_str()
                        )));
                    }
                    column = column.push(SearchResult::grid_view(
                        &results[..results_len],
                        spacing,
                        grid_width,
                        Message::SelectSearchResult,
                    ));
                    column.into()
                }
                None => match self
                    .nav_model
                    .active_data::<NavPage>()
                    .map_or(NavPage::default(), |nav_page| *nav_page)
                {
                    NavPage::Explore => {
                        match self.explore_page_opt {
                            Some(explore_page) => {
                                let mut column = widget::column::with_capacity(2)
                                    .spacing(space_xxs)
                                    .width(Length::Fill);
                                column = column.push(
                                    widget::container(widget::text::title4(explore_page.title()))
                                        .padding(title_padding),
                                );
                                //TODO: ensure explore_page matches
                                match self.explore_results.get(&explore_page) {
                                    Some(results) => {
                                        //TODO: paging or dynamic load
                                        let results_len = cmp::min(results.len(), MAX_RESULTS);

                                        if results.is_empty() {
                                            //TODO: no results message?
                                        }
                                        column = column.push(SearchResult::grid_view(
                                            &results[..results_len],
                                            spacing,
                                            grid_width,
                                            move |result_i| {
                                                Message::SelectExploreResult(explore_page, result_i)
                                            },
                                        ));
                                    }
                                    None => {
                                        // Show loading indicator
                                        return column
                                            .push(self.loading_indicator(&fl!("loading")))
                                            .height(Length::Fixed(size.height))
                                            .into();
                                    }
                                }
                                column.into()
                            }
                            None => {
                                // Show loading indicator if no results yet
                                if self.explore_results.is_empty() {
                                    widget::container(self.loading_indicator(&fl!("loading")))
                                        .height(Length::Fixed(size.height))
                                        .into()
                                } else {
                                    let explore_pages = ExplorePage::all();
                                    let mut column =
                                        widget::column::with_capacity(explore_pages.len())
                                            .spacing(space_xl)
                                            .width(Length::Fill);
                                    for explore_page in explore_pages.iter() {
                                        //TODO: ensure explore_page matches
                                        match self.explore_results.get(explore_page) {
                                            Some(results) if !results.is_empty() => {
                                                let GridMetrics { cols, .. } =
                                                    SearchResult::grid_metrics(
                                                        &spacing, grid_width,
                                                    );

                                                let max_results =
                                                    Self::explore_section_max_results(cols);
                                                let results_len =
                                                    cmp::min(results.len(), max_results);

                                                column = column.push(
                                                    widget::column::with_children(vec![
                                                        widget::row::with_children([
                                                            widget::mouse_area(
                                                                widget::text::title4(
                                                                    explore_page.title(),
                                                                ),
                                                            )
                                                            .on_press(Message::ExplorePage(Some(
                                                                *explore_page,
                                                            )))
                                                            .into(),
                                                            widget::button::icon(
                                                                icon_cache_handle(
                                                                    "go-next-symbolic",
                                                                    16,
                                                                ),
                                                            )
                                                            .on_press(Message::ExplorePage(Some(
                                                                *explore_page,
                                                            )))
                                                            .into(),
                                                        ])
                                                        .align_y(Alignment::Center)
                                                        .padding(title_padding)
                                                        .into(),
                                                        SearchResult::grid_view(
                                                            &results[..results_len],
                                                            spacing,
                                                            grid_width,
                                                            |result_i| {
                                                                Message::SelectExploreResult(
                                                                    *explore_page,
                                                                    result_i,
                                                                )
                                                            },
                                                        )
                                                        .into(),
                                                    ])
                                                    .spacing(space_xxs),
                                                );
                                            }
                                            _ => {}
                                        }
                                    }
                                    column.into()
                                }
                            }
                        }
                    }
                    NavPage::Installed => {
                        let mut column = widget::column::with_capacity(3)
                            .spacing(space_xxs)
                            .width(Length::Fill);
                        column = column.push(
                            widget::container(widget::text::title2(NavPage::Installed.title()))
                                .padding(title_padding),
                        );
                        match &self.installed_results {
                            Some(installed) => {
                                if installed.is_empty() {
                                    column =
                                        column.push(widget::text(fl!("no-installed-applications")));
                                }

                                let GridMetrics {
                                    cols,
                                    item_width,
                                    column_spacing,
                                } = Package::grid_metrics(&spacing, grid_width);
                                let mut grid = widget::grid();
                                let mut col = 0;
                                for (installed_i, result) in installed.iter().enumerate() {
                                    if col >= cols {
                                        grid = grid.insert_row();
                                        col = 0;
                                    }
                                    let mut buttons = Vec::with_capacity(1);
                                    if let Some(desktop_id) = result.info.desktop_ids.first() {
                                        buttons.push(
                                            widget::button::standard(fl!("open"))
                                                .on_press(Message::OpenDesktopId(
                                                    desktop_id.clone(),
                                                    Default::default(),
                                                ))
                                                .into(),
                                        );
                                    } else {
                                        buttons.push(
                                            widget::space::vertical().height(Length::Shrink).into(),
                                        );
                                    }
                                    grid = grid.push(
                                        widget::mouse_area(package_card_view(
                                            &result.info,
                                            result.icon_opt.as_ref(),
                                            buttons,
                                            &spacing,
                                            item_width,
                                        ))
                                        .on_press(Message::SelectInstalled(installed_i)),
                                    );
                                    col += 1;
                                }
                                column = column.push(
                                    grid.column_spacing(column_spacing)
                                        .row_spacing(column_spacing),
                                );
                            }
                            None => {
                                //TODO: loading message?
                            }
                        }
                        column.into()
                    }
                    //TODO: reduce duplication
                    NavPage::Updates => {
                        let mut column = widget::column::with_capacity(3)
                            .spacing(space_xxs)
                            .width(Length::Fill);
                        match &self.updates {
                            Some(updates) => {
                                if updates.is_empty() {
                                    column = column
                                        .push(
                                            widget::container(widget::text::title2(
                                                NavPage::Updates.title(),
                                            ))
                                            .padding(title_padding),
                                        )
                                        .push(
                                            widget::column::with_capacity(2)
                                                .spacing(space_s)
                                                .padding([space_l, 0])
                                                .width(Length::Fill)
                                                .align_x(Alignment::Center)
                                                .push(widget::text::body(fl!("no-updates")))
                                                .push(
                                                    widget::button::standard(fl!(
                                                        "check-for-updates"
                                                    ))
                                                    .on_press(Message::CheckUpdates),
                                                ),
                                        );
                                } else {
                                    column = column.push(
                                        widget::flex_row(vec![
                                            widget::text::title2(NavPage::Updates.title()).into(),
                                            widget::space::horizontal().into(),
                                            widget::row::with_capacity(2)
                                                .align_y(Alignment::Center)
                                                .spacing(space_xxs)
                                                .push(
                                                    widget::button::standard(fl!(
                                                        "check-for-updates"
                                                    ))
                                                    .on_press(Message::CheckUpdates),
                                                )
                                                .push(
                                                    widget::button::standard(fl!("update-all"))
                                                        .on_press(Message::UpdateAll),
                                                )
                                                .into(),
                                        ])
                                        .align_items(Alignment::Center)
                                        .padding(title_padding),
                                    );
                                }

                                let GridMetrics {
                                    cols,
                                    item_width,
                                    column_spacing,
                                } = Package::grid_metrics(&spacing, grid_width);
                                let mut grid = widget::grid();
                                let mut col = 0;
                                for (updates_i, (backend_name, package)) in
                                    updates.iter().enumerate()
                                {
                                    let mut waiting_refresh = false;
                                    for (other_backend_name, source_id, package_id) in self
                                        .waiting_installed
                                        .iter()
                                        .chain(self.waiting_updates.iter())
                                    {
                                        if other_backend_name == backend_name
                                            && source_id == &package.info.source_id
                                            && package_id == &package.id
                                        {
                                            waiting_refresh = true;
                                            break;
                                        }
                                    }
                                    let mut progress_opt = None;
                                    for (_id, (op, progress)) in self.pending_operations.iter() {
                                        if &op.backend_name == backend_name
                                            && op.infos.iter().any(|info| {
                                                info.source_id == package.info.source_id
                                            })
                                            && op
                                                .package_ids
                                                .iter()
                                                .any(|package_id| package_id == &package.id)
                                        {
                                            progress_opt = Some(*progress);
                                            break;
                                        }
                                    }
                                    let controls = if let Some(progress) = progress_opt {
                                        vec![
                                            widget::determinate_linear(progress)
                                                .width(Length::Fill)
                                                .girth(Length::Fixed(4.0))
                                                .into(),
                                        ]
                                    } else if waiting_refresh {
                                        vec![]
                                    } else {
                                        vec![
                                            widget::button::standard(fl!("update"))
                                                .on_press(Message::Operation(
                                                    OperationKind::Update,
                                                    *backend_name,
                                                    package.id.clone(),
                                                    package.info.clone(),
                                                ))
                                                .into(),
                                            widget::button::icon(widget::icon::from_name(
                                                "help-info-symbolic",
                                            ))
                                            .class(theme::Button::Standard)
                                            .on_press(Message::ToggleContextPage(
                                                ContextPage::ReleaseNotes(
                                                    updates_i,
                                                    package.info.name.clone(),
                                                ),
                                            ))
                                            .into(),
                                        ]
                                    };
                                    if col >= cols {
                                        grid = grid.insert_row();
                                        col = 0;
                                    }
                                    grid = grid.push(
                                        widget::mouse_area(
                                            package.card_view(controls, &spacing, item_width),
                                        )
                                        .on_press(Message::SelectUpdates(updates_i)),
                                    );
                                    col += 1;
                                }
                                column = column.push(
                                    grid.column_spacing(column_spacing)
                                        .row_spacing(column_spacing),
                                );
                            }
                            None => {
                                return widget::column::with_capacity(2)
                                    .spacing(space_xxs)
                                    .width(Length::Fill)
                                    .height(Length::Fixed(size.height))
                                    .push(
                                        widget::container(widget::text::title2(
                                            NavPage::Updates.title(),
                                        ))
                                        .padding(title_padding),
                                    )
                                    .push(self.loading_indicator(&fl!("checking-for-updates")))
                                    .into();
                            }
                        }
                        column.into()
                    }
                    //TODO: reduce duplication
                    nav_page => {
                        // Show loading indicator when no results for current page
                        if !self.has_category_results_for_page(nav_page) {
                            return widget::column::with_capacity(2)
                                .spacing(space_xxs)
                                .width(Length::Fill)
                                .height(Length::Fixed(size.height))
                                .push(
                                    widget::container(widget::text::title2(nav_page.title()))
                                        .padding(title_padding),
                                )
                                .push(self.loading_indicator(&fl!("loading")))
                                .into();
                        }

                        let mut column = widget::column::with_capacity(3)
                            .spacing(space_xxs)
                            .width(Length::Fill);
                        column = column.push(
                            widget::container(widget::text::title2(nav_page.title()))
                                .padding(title_padding),
                        );
                        if matches!(nav_page, NavPage::Applets) {
                            let sources = self.sources();
                            if !sources.is_empty()
                                && sources.iter().any(|source| {
                                    matches!(
                                        source.kind,
                                        SourceKind::Recommended { enabled: false, .. }
                                    )
                                })
                            {
                                column = column.push(
                                    widget::column::with_children([
                                        widget::space::vertical().height(space_m).into(),
                                        widget::text(fl!("enable-flathub-cosmic")).into(),
                                        widget::space::vertical().height(space_m).into(),
                                        widget::button::standard(fl!("manage-repositories"))
                                            .on_press(Message::ToggleContextPage(
                                                ContextPage::Repositories,
                                            ))
                                            .into(),
                                        widget::space::vertical().height(space_l).into(),
                                    ])
                                    .align_x(Alignment::Center)
                                    .width(Length::Fill),
                                );
                            }
                        }
                        //TODO: ensure category matches?
                        if let Some((_, results)) = &self.category_results {
                            //TODO: paging or dynamic load
                            let results_len = cmp::min(results.len(), MAX_RESULTS);

                            if results.is_empty() {
                                //TODO: no results message?
                            }

                            column = column.push(SearchResult::grid_view(
                                &results[..results_len],
                                spacing,
                                grid_width,
                                Message::SelectCategoryResult,
                            ));
                        }
                        column.into()
                    }
                },
            },
        }
    }
}
