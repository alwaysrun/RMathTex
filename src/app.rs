//! Application state, two-pane UI and the four output transactions.

use std::time::{Duration, Instant};

use eframe::egui::text::{CCursor, CCursorRange};
use eframe::egui::{self, Key, KeyboardShortcut, Modifiers, RichText, Sense};

use crate::catalog;
use crate::clipboard;
use crate::config::{self, WindowGeometry};
use crate::convert;
use crate::export;
use crate::linearmath;
use crate::model::{
    self, to_markdown, AppError, CoverageLevel, Delimiter, ExitSavePolicy, ExportStyle,
    ExportTarget, Level, NormalizedSource, Notice, PngBackgroundChoice, RenderKey, Rendered,
    ThemeChoice, AUTO_FLAVOR_FALLBACK, CONFIG_VERSION, DEBOUNCE_MS, DIALOG_ACTIONS_GAP,
    DIALOG_TEXT_SLACK, DPI_CHOICES, EDITOR_ROWS, FIND_FIELD_WIDTH, FONT_SIZE_RANGE,
    HINT_COPY_MARKDOWN, HINT_COPY_OFFICE, HINT_EXIT_POLICY, MSG_CANCELLED, MSG_CONFIG_SAVED,
    MSG_COPY_OK, MSG_DOCX_OMML_FAILED, MSG_DOC_COPY_OK, MSG_DOC_IMAGE_UNSUPPORTED,
    MSG_DOC_MD_COPY_OK, MSG_DOC_MD_EXPORT_OK, MSG_DOC_READY, MSG_EMPTY_SOURCE, MSG_EXIT_UNSAVED,
    MSG_EXPORT_OK, MSG_EXTENDED, MSG_FIND_NONE, MSG_IMPORT_OK, MSG_MATHML_UNAVAILABLE,
    MSG_MD_COPY_OK, MSG_MD_EXPORT_OK, MSG_OMML_UNAVAILABLE, MSG_PLAIN_ONLY, MSG_READY,
    MSG_REPLACE_ALL_OK, MSG_RTF_UNAVAILABLE, MSG_UI_FONT_MISSING, MSG_UNSUPPORTED, RTF_FORMAT_NAME,
    SOURCE_PANEL_FRACTION, TEXT_EDIT_MARGIN_Y,
};
use crate::render::Renderer;

/// All in-memory state of the editor; the favorites list, the window rectangle
/// and the settings-menu choices are persisted through [`config::Config`].
pub struct RMathTexApp {
    source: String,
    normalized: NormalizedSource,
    renderer: Renderer,
    cache: Option<Rendered>,
    last_edit: Option<Instant>,
    font_size_pt: i64,
    display_override: Option<bool>,
    theme: ThemeChoice,
    dpi: i64,
    png_background: PngBackgroundChoice,
    markdown_flavor: Option<Delimiter>,
    favorites: Vec<String>,
    window: Option<WindowGeometry>,
    /// Whether the startup file was readable; a corrupt file must not be
    /// overwritten by the implicit shutdown save.
    config_loaded: bool,
    show_favorites_manager: bool,
    notice: Notice,
    /// Criterion deciding whether closing the window needs confirmation.
    exit_policy: ExitSavePolicy,
    /// Whether the current editor content was exported to a file.
    exported_since_edit: bool,
    /// Whether the current editor content was copied to the clipboard.
    copied_since_edit: bool,
    show_exit_confirm: bool,
    /// Set once the prompt was accepted, so the pending close is not cancelled.
    exit_confirmed: bool,
    /// Whether an IME candidate window is composing into the source editor.
    ///
    /// egui stores the raw preedit (pinyin) in the bound string, so the preview
    /// must not refresh until the candidate is committed.
    ime_composing: bool,
    /// Whether the find/replace bar is shown above the source editor.
    show_find_replace: bool,
    /// Text searched in the editor.
    find_query: String,
    /// Replacement applied by the replace actions; empty means delete.
    replace_text: String,
    /// Whether the search compares characters case-sensitively.
    match_case: bool,
}

impl RMathTexApp {
    /// Builds the app; the embedded math font is the only fallible startup step.
    pub fn new(
        creation: &eframe::CreationContext<'_>,
        startup: Result<config::Config, AppError>,
    ) -> Result<Self, AppError> {
        let renderer = Renderer::new()?;
        let (settings, config_error) = match startup {
            Ok(config) => (config, None),
            Err(error) => (config::Config::default(), Some(error)),
        };
        let font_ready = install_ui_font(&creation.egui_ctx);
        let config_loaded = config_error.is_none();
        apply_window_theme(&creation.egui_ctx, settings.theme);
        let notice = match (config_error, font_ready) {
            (Some(error), false) => Notice::warn(
                error.code,
                format!("{}；{}", error.message, MSG_UI_FONT_MISSING),
            ),
            (Some(error), true) => Notice::warn(error.code, error.message),
            (None, false) => Notice::warn("E501", MSG_UI_FONT_MISSING),
            (None, true) => Notice::info(MSG_READY),
        };
        Ok(Self {
            source: String::new(),
            normalized: model::normalize_source(""),
            renderer,
            cache: None,
            last_edit: None,
            font_size_pt: settings.font_size_pt,
            display_override: settings.display,
            theme: settings.theme,
            dpi: settings.dpi,
            png_background: settings.png_background,
            markdown_flavor: settings.markdown_flavor,
            favorites: settings.favorites,
            window: settings.window,
            config_loaded,
            show_favorites_manager: false,
            notice,
            exit_policy: settings.exit_policy,
            exported_since_edit: false,
            copied_since_edit: false,
            show_exit_confirm: false,
            exit_confirmed: false,
            ime_composing: false,
            show_find_replace: false,
            find_query: String::new(),
            replace_text: String::new(),
            match_case: false,
        })
    }

    /// Effective display switch: explicit user choice wins over the form hint.
    fn display(&self) -> bool {
        self.display_override
            .unwrap_or_else(|| self.normalized.style_hint.unwrap_or(false))
    }

    /// Applies the effective theme to the whole UI.
    ///
    /// `System` resolves against the Windows light/dark preference reported by
    /// eframe; forcing a theme keeps working even when Windows reports the
    /// opposite mode, because the visuals are re-derived every frame.
    fn sync_theme(&self, ctx: &egui::Context, system_theme: Option<eframe::Theme>) {
        let desired = match self.theme {
            ThemeChoice::System => system_theme.unwrap_or(eframe::Theme::Light).egui_visuals(),
            ThemeChoice::Light => egui::Visuals::light(),
            ThemeChoice::Dark => egui::Visuals::dark(),
        };
        if ctx.style().visuals.dark_mode != desired.dark_mode {
            ctx.set_visuals(desired);
        }
    }

    fn render_key(&self, ctx: &egui::Context, wrap_width: Option<f32>) -> RenderKey {
        let color = ctx.style().visuals.text_color().to_array();
        let rgb = [color[0], color[1], color[2]];
        match wrap_width {
            Some(width) => RenderKey::document(
                &self.normalized.body,
                self.font_size_pt,
                ctx.pixels_per_point(),
                rgb,
                width,
            ),
            None => RenderKey::new(
                &self.normalized.body,
                self.font_size_pt,
                self.display(),
                ctx.pixels_per_point(),
                rgb,
            ),
        }
    }

    fn export_style(&self) -> ExportStyle {
        ExportStyle {
            display: self.display(),
            dpi: self.dpi,
            background: self.png_background,
            ..ExportStyle::default()
        }
    }

    fn effective_flavor(&self) -> Delimiter {
        match self.markdown_flavor {
            Some(flavor) => flavor,
            None if self.normalized.delimiter == Delimiter::None => AUTO_FLAVOR_FALLBACK,
            None => self.normalized.delimiter,
        }
    }

    /// Pure read: wraps the normalized body for all three Markdown paths.
    ///
    /// Document mode has no wrapper: the original Markdown is the payload.
    fn markdown_output(&self) -> String {
        if self.normalized.document.is_some() {
            return self.normalized.body.clone();
        }
        to_markdown(&self.normalized.body, self.effective_flavor())
    }

    fn on_source_changed(&mut self) {
        self.normalized = model::normalize_source(&self.source);
        self.display_override = None;
        self.last_edit = Some(Instant::now());
        self.mark_edited();
        self.notice = if let Some(document) = &self.normalized.document {
            match model::validate_size(&self.normalized.body) {
                Some(error) => Notice::error(error.code, error.message),
                None => Notice::info(fill(
                    MSG_DOC_READY,
                    &[("count", &document.formula_count().to_string())],
                )),
            }
        } else if let Some(error) = model::validate_source(&self.normalized.body) {
            Notice::error(error.code, error.message)
        } else if let Some(warning) = self.normalized.warning {
            Notice::warn("E104", warning)
        } else {
            Notice::info(MSG_READY)
        };
    }

    /// Tracks the IME composition state of the source editor.
    ///
    /// egui inserts the preedit (pinyin) directly into the bound string and keeps
    /// it there while the candidate window is paused, so the state must persist
    /// across frames instead of looking only at the current input events.
    fn track_ime_state(&mut self, ctx: &egui::Context) {
        ctx.input(|input| {
            for event in &input.events {
                match event {
                    egui::Event::Ime(egui::ImeEvent::Preedit(text)) => {
                        self.ime_composing = !text.is_empty();
                    }
                    egui::Event::Ime(egui::ImeEvent::Commit(_) | egui::ImeEvent::Disabled) => {
                        self.ime_composing = false
                    }
                    _ => {}
                }
            }
        });
    }

    fn precheck(&self) -> Option<AppError> {
        if let Some(document) = &self.normalized.document {
            if document.formula_count() == 0 {
                return Some(AppError::new("E103", MSG_EMPTY_SOURCE));
            }
            return model::validate_size(&self.normalized.body);
        }
        if self.normalized.body.is_empty() {
            return Some(AppError::new("E103", MSG_EMPTY_SOURCE));
        }
        model::validate_source(&self.normalized.body)
    }

    fn fail(&mut self, error: AppError) {
        self.notice = Notice::error(error.code, error.message);
    }

    // ------------------------------------------------------------- exit guard

    /// Forgets the output history, because the editor content just changed and
    /// the previous copy or export no longer covers it.
    fn mark_edited(&mut self) {
        self.exported_since_edit = false;
        self.copied_since_edit = false;
    }

    /// Whether closing the window would drop content that counts as unsaved.
    fn requires_exit_confirmation(&self) -> bool {
        self.exit_policy.requires_confirmation(
            !self.normalized.body.is_empty(),
            self.exported_since_edit,
            self.copied_since_edit,
        )
    }

    /// Handles the menu entry: closes at once, or asks for confirmation first.
    fn request_exit(&mut self, ctx: &egui::Context) {
        if self.requires_exit_confirmation() {
            self.show_exit_confirm = true;
        } else {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    /// Converts an OS close request into a confirmation prompt while the edited
    /// formula has no saved output.
    fn intercept_close(&mut self, ctx: &egui::Context) {
        if self.exit_confirmed || !ctx.input(|input| input.viewport().close_requested()) {
            return;
        }
        if self.requires_exit_confirmation() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.show_exit_confirm = true;
        }
    }

    fn exit_confirmation(&mut self, ctx: &egui::Context) {
        if !self.show_exit_confirm {
            return;
        }
        egui::Window::new("退出确认")
            .order(egui::Order::Foreground)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                // Auto-sized windows grow every frame when a right-to-left row
                // fills them, so pin the width to the text instead.
                ui.set_width(exit_dialog_width(ui));
                ui.label(MSG_EXIT_UNSAVED);
                ui.label(RichText::new(HINT_EXIT_POLICY).small().weak());
                ui.add_space(DIALOG_ACTIONS_GAP);
                // Standard confirmation layout: actions right aligned, the
                // primary action rightmost, the safer one next to it.
                //
                // The row height must be bounded explicitly: an unbounded
                // right-to-left layout inside an auto-sized window claims the
                // whole remaining height and turns the prompt into a tall box.
                let row = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
                ui.allocate_ui_with_layout(
                    row,
                    egui::Layout::right_to_left(egui::Align::Center),
                    |ui| {
                        if ui.button("仍然退出").clicked() {
                            self.show_exit_confirm = false;
                            self.exit_confirmed = true;
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        if ui.button("继续编辑").clicked() {
                            self.show_exit_confirm = false;
                        }
                    },
                );
            });
    }

    // ------------------------------------------------------------- transactions

    fn copy_office(&mut self) {
        if let Some(error) = self.precheck() {
            self.fail(error);
            return;
        }
        if let Some(document) = self.normalized.document.clone() {
            match convert::document_to_html(&document) {
                Ok(fragment) => match clipboard::write_document(&fragment, &self.normalized.body) {
                    Ok(written) => {
                        self.copied_since_edit = true;
                        self.notice = Notice::info(fill(
                            MSG_DOC_COPY_OK,
                            &[("formats", &written.join(" + "))],
                        ));
                    }
                    Err(error) => self.fail(error),
                },
                Err(error) => self.fail(error),
            }
            return;
        }
        let body = self.normalized.body.clone();
        let display = self.display();
        let coverage = convert::check_capability(&body);
        if coverage.level == CoverageLevel::Unsupported {
            let text = fill(
                MSG_UNSUPPORTED,
                &[("commands", &coverage.blocked.join(", "))],
            );
            self.notice = Notice::error("E302", text);
            return;
        }
        let rows = model::source_rows(&body);
        let (mathml, omml) = if rows.len() > 1 {
            (
                convert::rows_to_mathml(&rows, display).ok(),
                convert::rows_to_omml(&rows).ok(),
            )
        } else {
            (
                convert::to_mathml(&body, display).ok(),
                convert::to_omml(&body).ok(),
            )
        };
        let written =
            match clipboard::write_office(&body, mathml.as_deref(), omml.as_deref(), display) {
                Ok(written) => written,
                Err(error) => return self.fail(error),
            };
        self.copied_since_edit = true;
        let base = fill(MSG_COPY_OK, &[("formats", &written.join(" + "))]);
        let rtf_written = written.contains(&RTF_FORMAT_NAME);
        let warning = if coverage.level == CoverageLevel::Extended {
            Some(("E305", MSG_EXTENDED))
        } else if mathml.is_none() && omml.is_none() {
            Some(("E303", MSG_PLAIN_ONLY))
        } else if omml.is_some() && !rtf_written {
            Some(("E306", MSG_RTF_UNAVAILABLE))
        } else if mathml.is_none() {
            Some(("E301", MSG_MATHML_UNAVAILABLE))
        } else if omml.is_none() {
            Some(("E303", MSG_OMML_UNAVAILABLE))
        } else {
            None
        };
        self.notice = match warning {
            Some((code, text)) => Notice::warn(code, format!("{base}；{text}")),
            None => Notice::info(base),
        };
    }

    fn import_office(&mut self) {
        match clipboard::read_office() {
            Ok(body) => {
                self.source = body;
                self.normalized = model::normalize_source(&self.source);
                self.display_override = None;
                self.last_edit = Some(Instant::now());
                self.mark_edited();
                self.notice = Notice::info(MSG_IMPORT_OK);
            }
            Err(error) => self.fail(error),
        }
    }

    fn copy_markdown(&mut self) {
        if let Some(error) = self.precheck() {
            self.fail(error);
            return;
        }
        let text = self.markdown_output();
        let document = self.normalized.document.is_some();
        let flavor = self.effective_flavor();
        match clipboard::write_text(&text) {
            Ok(()) => {
                self.copied_since_edit = true;
                self.notice = if document {
                    Notice::info(MSG_DOC_MD_COPY_OK)
                } else {
                    Notice::info(fill(MSG_MD_COPY_OK, &[("flavor", flavor.flavor_name())]))
                };
            }
            Err(error) => self.fail(error),
        }
    }

    fn export_target(&mut self, target: ExportTarget) {
        if let Some(error) = self.precheck() {
            self.fail(error);
            return;
        }
        let document = self.normalized.document.is_some();
        if document {
            if matches!(target, ExportTarget::Svg | ExportTarget::Png) {
                self.fail(AppError::new("E606", MSG_DOC_IMAGE_UNSUPPORTED));
                return;
            }
        } else {
            let coverage = convert::check_capability(&self.normalized.body);
            if coverage.level == CoverageLevel::Unsupported {
                let text = fill(
                    MSG_UNSUPPORTED,
                    &[("commands", &coverage.blocked.join(", "))],
                );
                self.notice = Notice::error("E302", text);
                return;
            }
        }
        let style = self.export_style();
        let bytes = match self.build_export(target, &style) {
            Ok(bytes) => bytes,
            Err(error) => return self.fail(error),
        };
        match export::save(target, &bytes) {
            Ok(Some(path)) => {
                self.exported_since_edit = true;
                let path = path.display().to_string();
                self.notice = if target == ExportTarget::Markdown {
                    if document {
                        Notice::info(fill(MSG_DOC_MD_EXPORT_OK, &[("path", &path)]))
                    } else {
                        Notice::info(fill(
                            MSG_MD_EXPORT_OK,
                            &[
                                ("flavor", self.effective_flavor().flavor_name()),
                                ("path", &path),
                            ],
                        ))
                    }
                } else {
                    Notice::info(fill(
                        MSG_EXPORT_OK,
                        &[
                            ("target", export::target_label(target)),
                            ("path", &path),
                            ("dpi", &style.dpi.to_string()),
                            ("background", background_label(style.background)),
                        ],
                    ))
                };
            }
            Ok(None) => {
                self.notice = Notice {
                    level: Level::Info,
                    text: MSG_CANCELLED.to_owned(),
                    code: Some("E604"),
                };
            }
            Err(error) => self.fail(error),
        }
    }

    fn build_export(&self, target: ExportTarget, style: &ExportStyle) -> Result<Vec<u8>, AppError> {
        if let Some(document) = &self.normalized.document {
            return match target {
                ExportTarget::Docx => export::docx_document(document),
                ExportTarget::Markdown => Ok(self.normalized.body.clone().into_bytes()),
                ExportTarget::Svg | ExportTarget::Png => {
                    Err(AppError::new("E606", MSG_DOC_IMAGE_UNSUPPORTED))
                }
            };
        }
        let body = &self.normalized.body;
        match target {
            ExportTarget::Svg => {
                let tree = self.renderer.layout_export(body, style)?;
                Ok(export::svg(&tree, style, self.renderer.font())?.into_bytes())
            }
            ExportTarget::Png => {
                let tree = self.renderer.layout_export(body, style)?;
                export::png(&tree, style, self.renderer.font())
            }
            ExportTarget::Docx => {
                let rows = model::source_rows(body)
                    .into_iter()
                    .map(|row| {
                        if row.is_empty() {
                            Ok(None)
                        } else {
                            convert::to_omml(row).map(Some)
                        }
                    })
                    .collect::<Result<Vec<_>, AppError>>()
                    .map_err(|error| AppError::caused("E602", MSG_DOCX_OMML_FAILED, error))?;
                export::docx(&rows, style.display)
            }
            ExportTarget::Markdown => Ok(self.markdown_output().into_bytes()),
        }
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        let copy = KeyboardShortcut::new(Modifiers::CTRL | Modifiers::SHIFT, Key::C);
        let paste = KeyboardShortcut::new(Modifiers::CTRL | Modifiers::SHIFT, Key::V);
        let markdown = KeyboardShortcut::new(Modifiers::CTRL | Modifiers::SHIFT, Key::M);
        let blank_line = KeyboardShortcut::new(Modifiers::CTRL, Key::Enter);
        let find = KeyboardShortcut::new(Modifiers::CTRL, Key::F);
        let replace = KeyboardShortcut::new(Modifiers::CTRL, Key::H);
        let (copy, paste, markdown, blank_line, find, replace) = ctx.input_mut(|input| {
            (
                input.consume_shortcut(&copy),
                input.consume_shortcut(&paste),
                input.consume_shortcut(&markdown),
                input.consume_shortcut(&blank_line),
                input.consume_shortcut(&find),
                input.consume_shortcut(&replace),
            )
        });
        if copy {
            self.copy_office();
            // Ctrl+Shift+C also reaches egui-winit as `Event::Copy`; the focused
            // editor would replace the Office formats with plain text.
            ctx.input_mut(|input| {
                input
                    .events
                    .retain(|event| !matches!(event, egui::Event::Copy))
            });
        }
        if paste {
            self.import_office();
            // Ctrl+Shift+V also reaches egui-winit as `Event::Paste`; the raw
            // UnicodeMath text would overwrite the imported formula.
            ctx.input_mut(|input| {
                input
                    .events
                    .retain(|event| !matches!(event, egui::Event::Paste(_)));
            });
        }
        if markdown {
            self.copy_markdown();
        }
        if blank_line {
            self.insert_blank_line(ctx, true);
        }
        if find {
            self.open_find_bar(ctx, false);
        }
        if replace {
            self.open_find_bar(ctx, true);
        }
        self.handle_find_keys(ctx);
    }

    // --------------------------------------------------------------------- UI

    fn menu_bar(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        egui::menu::bar(ui, |ui| {
            ui.menu_button("文件", |ui| {
                for target in [
                    ExportTarget::Svg,
                    ExportTarget::Png,
                    ExportTarget::Docx,
                    ExportTarget::Markdown,
                ] {
                    if ui
                        .button(format!("导出 {}", export::target_label(target)))
                        .clicked()
                    {
                        ui.close_menu();
                        self.export_target(target);
                    }
                }
                ui.separator();
                if ui.button("退出").clicked() {
                    ui.close_menu();
                    self.request_exit(ctx);
                }
            });
            ui.menu_button("编辑", |ui| {
                if ui
                    .add(egui::Button::new("复制到 Office").shortcut_text("Ctrl+Shift+C"))
                    .clicked()
                {
                    ui.close_menu();
                    self.copy_office();
                }
                if ui
                    .add(egui::Button::new("从 Office 导入").shortcut_text("Ctrl+Shift+V"))
                    .clicked()
                {
                    ui.close_menu();
                    self.import_office();
                }
                if ui
                    .add(egui::Button::new("复制为 Markdown").shortcut_text("Ctrl+Shift+M"))
                    .clicked()
                {
                    ui.close_menu();
                    self.copy_markdown();
                }
                ui.separator();
                if ui
                    .add(egui::Button::new("查找/替换").shortcut_text("Ctrl+F"))
                    .clicked()
                {
                    ui.close_menu();
                    self.open_find_bar(ctx, false);
                }
                if ui
                    .add(egui::Button::new("插入空行").shortcut_text("Ctrl+Enter"))
                    .clicked()
                {
                    ui.close_menu();
                    self.insert_blank_line(ctx, false);
                }
            });
            ui.menu_button("公式", |ui| self.formula_menu(ctx, ui));
            ui.menu_button("设置", |ui| self.settings_menu(ctx, ui));
            ui.menu_button("常用公式", |ui| {
                if ui.button("管理常用公式…").clicked() {
                    ui.close_menu();
                    self.show_favorites_manager = true;
                }
                ui.separator();
                if ui.button("恢复默认").clicked() {
                    ui.close_menu();
                    self.reset_favorites();
                }
            });
        });
    }

    fn formula_menu(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        for category in catalog::FORMULA_CATEGORIES {
            ui.menu_button(category.name, |ui| {
                for entry in category.entries {
                    let text = format!("{}   {}", entry.label, entry.latex);
                    if ui.button(text).clicked() {
                        ui.close_menu();
                        self.insert_snippet(ctx, entry.latex);
                    }
                }
            });
        }
    }

    fn settings_menu(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        ui.menu_button("字号", |ui| {
            let response =
                ui.add(egui::Slider::new(&mut self.font_size_pt, FONT_SIZE_RANGE).suffix(" pt"));
            // The slider reports `changed` on every drag frame, so persist once
            // the drag ends (or immediately for keyboard adjustments).
            if response.drag_stopped() || (response.changed() && !response.dragged()) {
                self.persist_config();
            }
        });
        ui.menu_button("排版", |ui| {
            let display = self.display();
            if ui.radio(display, "Display").clicked() {
                self.display_override = Some(true);
                self.persist_config();
                ui.close_menu();
            }
            if ui.radio(!display, "Text").clicked() {
                self.display_override = Some(false);
                self.persist_config();
                ui.close_menu();
            }
        });
        ui.menu_button("主题", |ui| {
            for (value, label) in [
                (ThemeChoice::System, "跟随系统"),
                (ThemeChoice::Light, "浅色"),
                (ThemeChoice::Dark, "深色"),
            ] {
                if ui.radio(self.theme == value, label).clicked() {
                    self.theme = value;
                    apply_window_theme(ctx, value);
                    self.persist_config();
                    ui.close_menu();
                }
            }
        });
        ui.menu_button("PNG 背景", |ui| {
            for (value, label) in [
                (PngBackgroundChoice::Transparent, "透明"),
                (PngBackgroundChoice::White, "白底"),
            ] {
                if ui.radio(self.png_background == value, label).clicked() {
                    self.png_background = value;
                    self.persist_config();
                    ui.close_menu();
                }
            }
        });
        ui.menu_button("PNG DPI", |ui| {
            for dpi in DPI_CHOICES {
                if ui.radio(self.dpi == dpi, dpi.to_string()).clicked() {
                    self.dpi = dpi;
                    self.persist_config();
                    ui.close_menu();
                }
            }
        });
        ui.menu_button("Markdown 形态", |ui| {
            if ui
                .radio(self.markdown_flavor.is_none(), "跟随输入")
                .clicked()
            {
                self.markdown_flavor = None;
                self.persist_config();
                ui.close_menu();
            }
            for delimiter in [Delimiter::Inline, Delimiter::Display, Delimiter::Fenced] {
                if ui
                    .radio(
                        self.markdown_flavor == Some(delimiter),
                        delimiter.flavor_name(),
                    )
                    .clicked()
                {
                    self.markdown_flavor = Some(delimiter);
                    self.persist_config();
                    ui.close_menu();
                }
            }
            ui.label(RichText::new("行内形态适合单行公式").small().weak());
        });
        ui.menu_button("退出提示", |ui| {
            for (value, label, hint) in [
                (
                    ExitSavePolicy::FileExportOnly,
                    "仅导出文件算已保存",
                    "默认：复制到剪贴板后退出仍会提示",
                ),
                (
                    ExitSavePolicy::AnyOutput,
                    "复制或导出都算已保存",
                    "成功复制或导出后退出不再提示",
                ),
            ] {
                if ui
                    .radio(self.exit_policy == value, label)
                    .on_hover_text(hint)
                    .clicked()
                {
                    self.exit_policy = value;
                    self.persist_config();
                    ui.close_menu();
                }
            }
        });
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            if ui
                .button("复制为Office")
                .on_hover_text(HINT_COPY_OFFICE)
                .clicked()
            {
                self.copy_office();
            }
            if ui
                .button("复制为MD")
                .on_hover_text(HINT_COPY_MARKDOWN)
                .clicked()
            {
                self.copy_markdown();
            }
            ui.separator();
            ui.label("字母");
            let mut selected = None;
            for entry in catalog::greek_palette() {
                if ui.button(entry.label).on_hover_text(entry.latex).clicked() {
                    selected = Some(entry.latex);
                }
            }
            if let Some(latex) = selected {
                self.insert_snippet(ui.ctx(), latex);
            }
        });
    }

    fn favorites_bar(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.label("公式");
            let mut selected = None;
            let mut shown = 0_usize;
            for id in &self.favorites {
                let Some(entry) = catalog::find(id) else {
                    continue;
                };
                // Greek letters are offered on the first toolbar row already.
                if catalog::is_greek(entry.id) {
                    continue;
                }
                shown += 1;
                if ui.button(entry.label).on_hover_text(entry.latex).clicked() {
                    selected = Some(entry.latex);
                }
            }
            if shown == 0 {
                ui.label(
                    RichText::new("未设定，可在「常用公式」菜单中添加")
                        .small()
                        .weak(),
                );
            }
            ui.separator();
            if ui.button("设定…").clicked() {
                self.show_favorites_manager = true;
            }
            if let Some(latex) = selected {
                self.insert_snippet(ctx, latex);
            }
        });
    }

    fn favorites_manager(&mut self, ctx: &egui::Context) {
        if !self.show_favorites_manager {
            return;
        }
        let mut open = self.show_favorites_manager;
        egui::Window::new("常用公式设定")
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .show(ctx, |ui| {
                ui.label("勾选需要显示在工具栏上的公式。");
                ui.label(
                    RichText::new("希腊字母固定显示在工具栏第一行，不在此处设定")
                        .small()
                        .weak(),
                );
                egui::ScrollArea::vertical()
                    .max_height(360.0)
                    .show(ui, |ui| {
                        for category in catalog::FORMULA_CATEGORIES {
                            if category.name == catalog::GREEK_CATEGORY_NAME {
                                continue;
                            }
                            egui::CollapsingHeader::new(category.name).show(ui, |ui| {
                                for entry in category.entries {
                                    let mut checked =
                                        self.favorites.iter().any(|id| id == entry.id);
                                    if ui
                                        .checkbox(
                                            &mut checked,
                                            format!("{}   {}", entry.label, entry.latex),
                                        )
                                        .changed()
                                    {
                                        self.set_favorite(entry.id, checked);
                                        self.persist_config();
                                    }
                                }
                            });
                        }
                    });
                if ui.button("恢复默认").clicked() {
                    self.reset_favorites();
                }
            });
        self.show_favorites_manager = open;
    }

    fn set_favorite(&mut self, id: &'static str, enabled: bool) {
        if enabled {
            if !self.favorites.iter().any(|favorite| favorite == id) {
                self.favorites.push(id.to_owned());
            }
        } else {
            self.favorites.retain(|favorite| favorite != id);
        }
        self.favorites = catalog::sanitize(&self.favorites);
    }

    fn reset_favorites(&mut self) {
        self.favorites = catalog::default_favorites();
        self.persist_config();
    }

    fn persist_config(&mut self) {
        match config::save(&self.config_snapshot()) {
            Ok(path) => {
                self.config_loaded = true;
                let path = path.display().to_string();
                self.notice = Notice::info(fill(MSG_CONFIG_SAVED, &[("path", &path)]));
            }
            Err(error) => self.fail(error),
        }
    }

    /// Snapshot of everything the configuration file owns.
    fn config_snapshot(&self) -> config::Config {
        config::Config {
            version: CONFIG_VERSION,
            favorites: self.favorites.clone(),
            window: self.window,
            font_size_pt: self.font_size_pt,
            display: self.display_override,
            theme: self.theme,
            png_background: self.png_background,
            dpi: self.dpi,
            markdown_flavor: self.markdown_flavor,
            exit_policy: self.exit_policy,
        }
    }

    /// Mirrors the current viewport rectangle into the persisted geometry.
    fn capture_window(&mut self, ctx: &egui::Context) {
        let (inner, outer, maximized, minimized) = ctx.input(|input| {
            let info = input.viewport();
            (
                info.inner_rect,
                info.outer_rect,
                info.maximized,
                info.minimized,
            )
        });
        // A minimized window reports a degenerate rectangle; keep the last one.
        if minimized == Some(true) {
            return;
        }
        let (Some(inner), Some(outer)) = (inner, outer) else {
            return;
        };
        self.window = Some(WindowGeometry {
            position: [outer.min.x, outer.min.y],
            size: [inner.width(), inner.height()],
            maximized: maximized.unwrap_or(false),
        });
    }

    /// Writes the final snapshot during shutdown, when no status notice can show.
    fn persist_on_exit(&mut self) {
        if !self.config_loaded {
            return;
        }
        if let Err(error) = config::save(&self.config_snapshot()) {
            // The window is already closing, so the log is the only remaining
            // sink; dropping the error would silently lose the saved settings.
            eprintln!("{}: {}", error.code, error.message);
        }
    }

    /// Replaces the editor selection with `snippet`, then moves the caret past it.
    fn insert_snippet(&mut self, ctx: &egui::Context, snippet: &str) {
        let id = Self::editor_id();
        let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
        let (start, end) = match state.cursor.char_range() {
            Some(range) => (
                range.primary.index.min(range.secondary.index),
                range.primary.index.max(range.secondary.index),
            ),
            None => {
                let end = self.source.chars().count();
                (end, end)
            }
        };
        let start_byte = char_to_byte(&self.source, start);
        let end_byte = char_to_byte(&self.source, end);
        self.source.replace_range(start_byte..end_byte, snippet);
        let cursor = start + snippet.chars().count();
        state
            .cursor
            .set_char_range(Some(CCursorRange::one(CCursor::new(cursor))));
        state.store(ctx, id);
        ctx.memory_mut(|memory| memory.request_focus(id));
        self.on_source_changed();
    }

    /// Inserts an empty line below the caret line, like an IDE's insert-line-below.
    ///
    /// `require_focus` keeps Ctrl+Enter from editing a pane the user is not
    /// typing in; the menu entry passes `false` because opening the menu already
    /// moved focus away from the editor.
    fn insert_blank_line(&mut self, ctx: &egui::Context, require_focus: bool) {
        let id = Self::editor_id();
        if require_focus && !ctx.memory(|memory| memory.has_focus(id)) {
            return;
        }
        let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
        let total = self.source.chars().count();
        let caret = state
            .cursor
            .char_range()
            .map_or(total, |range| range.primary.index.min(total));
        let line_end = caret
            + self
                .source
                .chars()
                .skip(caret)
                .take_while(|character| *character != '\n')
                .count();
        self.source
            .insert(char_to_byte(&self.source, line_end), '\n');
        let cursor = line_end + 1;
        state
            .cursor
            .set_char_range(Some(CCursorRange::one(CCursor::new(cursor))));
        state.store(ctx, id);
        ctx.memory_mut(|memory| memory.request_focus(id));
        self.on_source_changed();
    }

    // ---------------------------------------------------------- find / replace

    /// Opens the find/replace bar, seeding the query from the current selection.
    ///
    /// A non-empty single-line selection becomes the query, matching the usual
    /// "find what I just selected" workflow.
    fn open_find_bar(&mut self, ctx: &egui::Context, focus_replace: bool) {
        if !self.show_find_replace {
            if let Some((start, end)) = self.editor_selection(ctx) {
                let selected: String = self.source.chars().skip(start).take(end - start).collect();
                if !selected.is_empty() && !selected.contains('\n') {
                    self.find_query = selected;
                }
            }
            self.show_find_replace = true;
        }
        let (id, length) = if focus_replace {
            (Self::replace_query_id(), self.replace_text.chars().count())
        } else {
            (Self::find_query_id(), self.find_query.chars().count())
        };
        let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
        state.cursor.set_char_range(Some(CCursorRange::two(
            CCursor::new(0),
            CCursor::new(length),
        )));
        state.store(ctx, id);
        ctx.memory_mut(|memory| memory.request_focus(id));
    }

    /// Closes the bar and returns keyboard focus to the source editor.
    fn close_find_bar(&mut self, ctx: &egui::Context) {
        self.show_find_replace = false;
        ctx.memory_mut(|memory| memory.request_focus(Self::editor_id()));
    }

    /// Current editor selection as sorted, clamped character indices.
    fn editor_selection(&self, ctx: &egui::Context) -> Option<(usize, usize)> {
        let state = egui::TextEdit::load_state(ctx, Self::editor_id())?;
        let range = state.cursor.char_range()?;
        let total = self.source.chars().count();
        let start = range.primary.index.min(range.secondary.index).min(total);
        let end = range.primary.index.max(range.secondary.index).min(total);
        Some((start, end))
    }

    /// Selects `start..end` in the editor and focuses it so the match is visible.
    fn select_in_editor(&self, ctx: &egui::Context, start: usize, end: usize) {
        let id = Self::editor_id();
        let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
        state.cursor.set_char_range(Some(CCursorRange::two(
            CCursor::new(start),
            CCursor::new(end),
        )));
        state.store(ctx, id);
        ctx.memory_mut(|memory| memory.request_focus(id));
    }

    /// Selects the next or previous occurrence of the query, wrapping around.
    fn find_next(&mut self, ctx: &egui::Context, backwards: bool) {
        let needle: Vec<char> = self.find_query.chars().collect();
        if needle.is_empty() {
            return;
        }
        let haystack: Vec<char> = self.source.chars().collect();
        let (start, end) = self.editor_selection(ctx).unwrap_or((0, 0));
        let found = if backwards {
            find_before(&haystack, &needle, start, self.match_case)
                .or_else(|| find_before(&haystack, &needle, haystack.len(), self.match_case))
        } else {
            find_at_or_after(&haystack, &needle, end, self.match_case)
                .or_else(|| find_at_or_after(&haystack, &needle, 0, self.match_case))
        };
        match found {
            Some(match_start) => {
                self.select_in_editor(ctx, match_start, match_start + needle.len())
            }
            None => self.show_find_notice(MSG_FIND_NONE),
        }
    }

    /// Shows a find/replace message unless an error or warning is pending.
    ///
    /// Replacements can invalidate the formula (size or nesting); that notice
    /// must survive, because it explains why the preview stopped updating.
    fn show_find_notice(&mut self, text: impl Into<String>) {
        if self.notice.level == Level::Info {
            self.notice = Notice::info(text);
        }
    }

    /// Replaces the selected occurrence, or jumps to the next one first.
    fn replace_current(&mut self, ctx: &egui::Context) {
        let needle: Vec<char> = self.find_query.chars().collect();
        if needle.is_empty() {
            return;
        }
        if let Some((start, end)) = self.editor_selection(ctx) {
            let selected_matches = end - start == needle.len()
                && self
                    .source
                    .chars()
                    .skip(start)
                    .take(end - start)
                    .zip(needle.iter())
                    .all(|(found, wanted)| char_eq(found, *wanted, self.match_case));
            if selected_matches {
                let replacement = self.replace_text.clone();
                let start_byte = char_to_byte(&self.source, start);
                let end_byte = char_to_byte(&self.source, end);
                self.source
                    .replace_range(start_byte..end_byte, &replacement);
                let caret = start + replacement.chars().count();
                self.on_source_changed();
                self.select_in_editor(ctx, caret, caret);
                self.find_next(ctx, false);
                return;
            }
        }
        self.find_next(ctx, false);
    }

    /// Replaces every occurrence of the query and reports the count.
    fn replace_all(&mut self, ctx: &egui::Context) {
        if self.find_query.is_empty() {
            return;
        }
        let (text, count) = replace_all_matches(
            &self.source,
            &self.find_query,
            &self.replace_text,
            self.match_case,
        );
        if count == 0 {
            self.show_find_notice(MSG_FIND_NONE);
            return;
        }
        let caret = self
            .editor_selection(ctx)
            .map_or(0, |(start, _)| start)
            .min(text.chars().count());
        self.source = text;
        self.on_source_changed();
        // Focus stays in the bar: Replace All is usually repeated or followed by
        // closing the bar, so only the stored caret has to remain valid.
        let id = Self::editor_id();
        let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
        state
            .cursor
            .set_char_range(Some(CCursorRange::one(CCursor::new(caret))));
        state.store(ctx, id);
        let text = fill(MSG_REPLACE_ALL_OK, &[("count", &count.to_string())]);
        self.show_find_notice(text);
    }

    /// Handles Enter navigation and Escape while the find bar is open.
    ///
    /// The editor keeps focus after a jump so the selection stays visible, so
    /// Enter is consumed here until the bar is closed; repeated presses then
    /// mean "find next" instead of newline insertion.
    fn handle_find_keys(&mut self, ctx: &egui::Context) {
        if !self.show_find_replace || self.ime_composing {
            return;
        }
        let (find_focus, replace_focus, editor_focus) = ctx.memory(|memory| {
            (
                memory.has_focus(Self::find_query_id()),
                memory.has_focus(Self::replace_query_id()),
                memory.has_focus(Self::editor_id()),
            )
        });
        if !ctx.memory(|memory| memory.any_popup_open()) {
            let escape = ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape));
            if escape {
                self.close_find_bar(ctx);
                return;
            }
        }
        if !(find_focus || replace_focus || editor_focus) {
            return;
        }
        // Shift+Enter must be consumed before the bare Enter, because
        // `consume_key` ignores the extra Shift modifier.
        let (shift_enter, enter) = ctx.input_mut(|input| {
            (
                input.consume_key(Modifiers::SHIFT, Key::Enter),
                input.consume_key(Modifiers::NONE, Key::Enter),
            )
        });
        if shift_enter {
            self.find_next(ctx, true);
        } else if enter {
            if replace_focus {
                self.replace_current(ctx);
            } else {
                self.find_next(ctx, false);
            }
        }
    }

    fn find_query_id() -> egui::Id {
        egui::Id::new("find_query_editor")
    }

    fn replace_query_id() -> egui::Id {
        egui::Id::new("replace_query_editor")
    }

    fn editor_id() -> egui::Id {
        egui::Id::new("latex_source_editor")
    }

    /// Turns a Ctrl+V paste of Word linear math into LaTeX.
    ///
    /// The paste event is consumed here, before `TextEdit` sees it, because the
    /// widget would otherwise insert the raw `█(a&=b+c@&=d+e)` text. Any other
    /// paste stays untouched for the standard editing path.
    fn absorb_linear_paste(&mut self, ctx: &egui::Context) {
        let id = Self::editor_id();
        if !ctx.memory(|memory| memory.has_focus(id)) {
            return;
        }
        let mut converted = None;
        ctx.input_mut(|input| {
            let mut kept = Vec::with_capacity(input.events.len());
            for event in std::mem::take(&mut input.events) {
                match &event {
                    egui::Event::Paste(text) if converted.is_none() => {
                        match linearmath::to_latex(text) {
                            Some(latex) => converted = Some(latex),
                            None => kept.push(event),
                        }
                    }
                    _ => kept.push(event),
                }
            }
            input.events = kept;
        });
        if let Some(latex) = converted {
            self.insert_snippet(ctx, &latex);
        }
    }

    /// Two-row find/replace bar shown above the source editor.
    fn find_replace_bar(&mut self, ui: &mut egui::Ui) {
        let has_query = !self.find_query.is_empty();
        ui.group(|ui| {
            ui.horizontal(|ui| {
                ui.label("查找");
                ui.add(
                    egui::TextEdit::singleline(&mut self.find_query)
                        .id(Self::find_query_id())
                        .hint_text("要查找的文本")
                        .desired_width(FIND_FIELD_WIDTH),
                );
                if ui
                    .add_enabled(has_query, egui::Button::new("上一个"))
                    .clicked()
                {
                    self.find_next(ui.ctx(), true);
                }
                if ui
                    .add_enabled(has_query, egui::Button::new("下一个"))
                    .clicked()
                {
                    self.find_next(ui.ctx(), false);
                }
                ui.checkbox(&mut self.match_case, "区分大小写");
                if has_query {
                    let count = count_matches(&self.source, &self.find_query, self.match_case);
                    let text = if count == 0 {
                        "无匹配".to_owned()
                    } else {
                        format!("{count} 处")
                    };
                    ui.label(RichText::new(text).small().weak());
                }
                if ui.small_button("✕").on_hover_text("关闭查找栏").clicked() {
                    self.close_find_bar(ui.ctx());
                }
            });
            ui.horizontal(|ui| {
                ui.label("替换");
                ui.add(
                    egui::TextEdit::singleline(&mut self.replace_text)
                        .id(Self::replace_query_id())
                        .hint_text("替换为（留空即删除）")
                        .desired_width(FIND_FIELD_WIDTH),
                );
                if ui
                    .add_enabled(has_query, egui::Button::new("替换"))
                    .clicked()
                {
                    self.replace_current(ui.ctx());
                }
                if ui
                    .add_enabled(has_query, egui::Button::new("全部替换"))
                    .clicked()
                {
                    self.replace_all(ui.ctx());
                }
                ui.label(
                    RichText::new("Enter 下一个 · Shift+Enter 上一个 · Esc 关闭")
                        .small()
                        .weak(),
                );
            });
        });
    }

    fn editor(&mut self, ui: &mut egui::Ui) {
        ui.label("LaTeX 源码");
        if self.show_find_replace {
            self.find_replace_bar(ui);
        }
        self.absorb_linear_paste(ui.ctx());
        egui::ScrollArea::vertical()
            .id_source("source_editor")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                // `desired_rows` is the only knob that stretches a multiline
                // TextEdit, so derive it from the panel height instead of
                // leaving the lower half of the panel empty.
                let row_height = ui.text_style_height(&egui::TextStyle::Monospace);
                let usable = (ui.available_height() - TEXT_EDIT_MARGIN_Y).max(0.0);
                let rows = (usable / row_height).floor() as usize;
                let response = ui.add(
                    egui::TextEdit::multiline(&mut self.source)
                        .id(Self::editor_id())
                        .code_editor()
                        .desired_rows(rows.max(EDITOR_ROWS))
                        .desired_width(f32::INFINITY),
                );
                if response.changed() && !self.ime_composing {
                    self.on_source_changed();
                }
            });
    }

    fn preview(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        // A refresh postponed during IME composition must still happen once the
        // candidate is committed, because that commit does not fire `changed()`.
        if !self.ime_composing && self.source != self.normalized.raw {
            self.on_source_changed();
        }
        if let Some(document) = self.normalized.document.clone() {
            self.preview_document(ctx, ui, &document);
            return;
        }
        if self.normalized.body.is_empty()
            || model::validate_source(&self.normalized.body).is_some()
        {
            self.cache = None;
            return;
        }
        egui::ScrollArea::both()
            .id_source("preview_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let origin = ui.available_rect_before_wrap().min;
                let key = self.render_key(ctx, None);
                let pending = self
                    .last_edit
                    .is_some_and(|edited| edited.elapsed() < Duration::from_millis(DEBOUNCE_MS));
                let stale = self.cached_stale(&key, origin);
                if pending {
                    ctx.request_repaint_after(Duration::from_millis(DEBOUNCE_MS));
                } else if stale {
                    self.last_edit = None;
                    match self.renderer.render(&self.normalized.body, key, origin) {
                        Ok(rendered) => self.cache = Some(rendered),
                        Err(error) => self.fail(error),
                    }
                }
                self.paint_cached(ui);
            });
    }

    /// Document preview: prose wraps at the panel width, formulas share the
    /// baseline of their line.
    fn preview_document(
        &mut self,
        ctx: &egui::Context,
        ui: &mut egui::Ui,
        document: &crate::document::Document,
    ) {
        if model::validate_size(&self.normalized.body).is_some() {
            self.cache = None;
            return;
        }
        egui::ScrollArea::vertical()
            .id_source("preview_scroll_document")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let origin = ui.available_rect_before_wrap().min;
                let wrap_width = ui.available_width().max(1.0);
                let key = self.render_key(ctx, Some(wrap_width));
                let pending = self
                    .last_edit
                    .is_some_and(|edited| edited.elapsed() < Duration::from_millis(DEBOUNCE_MS));
                let stale = self.cached_stale(&key, origin);
                if pending {
                    ctx.request_repaint_after(Duration::from_millis(DEBOUNCE_MS));
                } else if stale {
                    self.last_edit = None;
                    match self
                        .renderer
                        .render_document(document, key, origin, wrap_width, ctx)
                    {
                        Ok(rendered) => self.cache = Some(rendered),
                        Err(error) => self.fail(error),
                    }
                }
                self.paint_cached(ui);
            });
    }

    fn cached_stale(&self, key: &RenderKey, origin: egui::Pos2) -> bool {
        match &self.cache {
            None => true,
            Some(cached) => cached.key != *key || cached.rect.min != origin,
        }
    }

    fn paint_cached(&self, ui: &mut egui::Ui) {
        if let Some(cached) = &self.cache {
            let size = cached.rect.size().max(egui::vec2(0.0, 0.0));
            ui.allocate_exact_size(size, Sense::hover());
            let painter = ui.painter();
            painter.add(egui::Shape::Vec(cached.shapes.clone()));
            paint_fallback_glyphs(painter, cached);
        }
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        let color = match self.notice.level {
            Level::Info => ui.visuals().text_color(),
            Level::Warn => egui::Color32::from_rgb(214, 137, 16),
            Level::Error => egui::Color32::from_rgb(200, 55, 55),
        };
        let text = match self.notice.code {
            Some(code) => format!("{} 〔{code}〕", self.notice.text),
            None => self.notice.text.clone(),
        };
        ui.add_space(2.0);
        ui.label(RichText::new(text).color(color));
        ui.add_space(2.0);
    }
}

impl eframe::App for RMathTexApp {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.sync_theme(ctx, frame.info().system_theme);
        self.track_ime_state(ctx);
        self.capture_window(ctx);
        self.intercept_close(ctx);
        self.handle_shortcuts(ctx);
        egui::TopBottomPanel::top("top").show(ctx, |ui| {
            self.menu_bar(ctx, ui);
            ui.separator();
            self.toolbar(ui);
            ui.separator();
            self.favorites_bar(ctx, ui);
        });
        egui::TopBottomPanel::bottom("status").show(ctx, |ui| self.status_bar(ui));
        // Preview on top, source below: the editor starts at one third of the
        // workspace and the panel handle rebalances the two areas.
        let source_height = ctx.available_rect().height() * SOURCE_PANEL_FRACTION;
        egui::TopBottomPanel::bottom("source")
            .resizable(true)
            .default_height(source_height)
            .show(ctx, |ui| self.editor(ui));
        egui::CentralPanel::default().show(ctx, |ui| self.preview(ctx, ui));
        self.favorites_manager(ctx);
        self.exit_confirmation(ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.persist_on_exit();
    }
}

/// Width of the exit confirmation, measured so the dialog is exactly as wide as
/// its longer text line instead of the runaway width of a right-to-left row.
fn exit_dialog_width(ui: &egui::Ui) -> f32 {
    let message_font = egui::TextStyle::Body.resolve(ui.style());
    let hint_font = egui::TextStyle::Small.resolve(ui.style());
    ui.fonts(|fonts| {
        let message = fonts
            .layout_no_wrap(
                MSG_EXIT_UNSAVED.to_owned(),
                message_font,
                egui::Color32::PLACEHOLDER,
            )
            .size()
            .x;
        let hint = fonts
            .layout_no_wrap(
                HINT_EXIT_POLICY.to_owned(),
                hint_font,
                egui::Color32::PLACEHOLDER,
            )
            .size()
            .x;
        message.max(hint) + DIALOG_TEXT_SLACK
    })
}

/// Paints characters the math face lacks with the UI font.
///
/// The math layout reserved a same-width placeholder for each label, so the
/// glyph only has to be centred on its recorded ink centre.
fn paint_fallback_glyphs(painter: &egui::Painter, rendered: &Rendered) {
    let [red, green, blue] = rendered.key.color;
    let color = egui::Color32::from_rgb(red, green, blue);
    for label in &rendered.labels {
        let font = egui::FontId::proportional(label.size);
        let galley = painter.layout_no_wrap(label.text.to_string(), font, color);
        let ink = galley.mesh_bounds.center();
        // An inkless fallback (zero-width or combining mark) has no bounds to
        // align on, so fall back to the galley box.
        let offset = if ink.is_finite() {
            ink.to_vec2()
        } else {
            galley.size() * 0.5
        };
        painter.galley(label.center - offset, galley, color);
    }
}

/// Registers Windows CJK and symbol fonts as fallbacks of the default families.
///
/// egui bundles Latin-only fonts, so Chinese labels and mathematical symbols
/// (`∓`, `∮`, `⟹`, …) render as tofu boxes unless system fonts are appended to
/// the family fallback chain. Returns `false` when no CJK candidate is readable
/// so the caller can report the degradation; symbol fonts are optional because
/// the CJK fonts already cover the common glyphs.
fn install_ui_font(ctx: &egui::Context) -> bool {
    let mut fonts = egui::FontDefinitions::default();
    let mut fallbacks: Vec<&'static str> = Vec::new();
    let cjk_ready = push_first_readable(&mut fonts, &model::UI_FONT_CANDIDATES, &mut fallbacks);
    push_first_readable(
        &mut fonts,
        &model::UI_SYMBOL_FONT_CANDIDATES,
        &mut fallbacks,
    );
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        let chain = fonts.families.entry(family).or_default();
        chain.extend(fallbacks.iter().map(|&name| name.to_owned()));
    }
    ctx.set_fonts(fonts);
    cjk_ready
}

/// Loads the first readable candidate into `fonts` and records its name in
/// `fallbacks`, preserving the candidate order as fallback priority.
fn push_first_readable(
    fonts: &mut egui::FontDefinitions,
    candidates: &[(&'static str, &'static str)],
    fallbacks: &mut Vec<&'static str>,
) -> bool {
    let Some((name, bytes)) = candidates
        .iter()
        .find_map(|(name, path)| std::fs::read(path).ok().map(|bytes| (*name, bytes)))
    else {
        return false;
    };
    fonts
        .font_data
        .insert(name.to_owned(), egui::FontData::from_owned(bytes));
    fallbacks.push(name);
    true
}

/// Applies the selected theme to the window frame only.
///
/// `ViewportCommand::SetTheme` recolours the native title bar; egui visuals are
/// set separately by [`RMathTexApp::sync_theme`], because the command alone
/// leaves the client area unstyled.
fn apply_window_theme(ctx: &egui::Context, theme: ThemeChoice) {
    let system = match theme {
        ThemeChoice::System => egui::SystemTheme::SystemDefault,
        ThemeChoice::Light => egui::SystemTheme::Light,
        ThemeChoice::Dark => egui::SystemTheme::Dark,
    };
    ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(system));
}

fn background_label(background: PngBackgroundChoice) -> &'static str {
    match background {
        PngBackgroundChoice::Transparent => "透明底",
        PngBackgroundChoice::White => "白底",
    }
}

/// Converts a character index into a byte offset, clamped to the text length.
fn char_to_byte(text: &str, index: usize) -> usize {
    text.char_indices()
        .nth(index)
        .map_or(text.len(), |(byte, _)| byte)
}

/// Character comparison used by the find/replace actions.
///
/// The case-insensitive branch falls back to the original character when a
/// case mapping expands to several characters, so indices cannot shift.
fn char_eq(found: char, wanted: char, match_case: bool) -> bool {
    if match_case {
        return found == wanted;
    }
    found == wanted || found.to_lowercase().eq(wanted.to_lowercase())
}

/// Whether `needle` occurs at `start` in `haystack`.
fn matches_at(haystack: &[char], needle: &[char], start: usize, match_case: bool) -> bool {
    start + needle.len() <= haystack.len()
        && haystack[start..start + needle.len()]
            .iter()
            .zip(needle)
            .all(|(found, wanted)| char_eq(*found, *wanted, match_case))
}

/// First occurrence of `needle` whose start is at or after `from`.
fn find_at_or_after(
    haystack: &[char],
    needle: &[char],
    from: usize,
    match_case: bool,
) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    (from..=haystack.len() - needle.len())
        .find(|start| matches_at(haystack, needle, *start, match_case))
}

/// Last occurrence of `needle` whose start is strictly before `before`.
fn find_before(
    haystack: &[char],
    needle: &[char],
    before: usize,
    match_case: bool,
) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    (0..before.min(haystack.len()))
        .rev()
        .find(|start| matches_at(haystack, needle, *start, match_case))
}

/// Counts non-overlapping occurrences of `needle` in `haystack`.
fn count_matches(haystack: &str, needle: &str, match_case: bool) -> usize {
    let needle: Vec<char> = needle.chars().collect();
    if needle.is_empty() {
        return 0;
    }
    let haystack: Vec<char> = haystack.chars().collect();
    let mut count = 0;
    let mut index = 0;
    while index < haystack.len() {
        if matches_at(&haystack, &needle, index, match_case) {
            count += 1;
            index += needle.len();
        } else {
            index += 1;
        }
    }
    count
}

/// Replaces every non-overlapping occurrence; returns the text and the count.
fn replace_all_matches(
    source: &str,
    needle: &str,
    replacement: &str,
    match_case: bool,
) -> (String, usize) {
    let needle: Vec<char> = needle.chars().collect();
    if needle.is_empty() {
        return (source.to_owned(), 0);
    }
    let chars: Vec<char> = source.chars().collect();
    let mut output = String::with_capacity(source.len());
    let mut count = 0;
    let mut index = 0;
    while index < chars.len() {
        if matches_at(&chars, &needle, index, match_case) {
            output.push_str(replacement);
            index += needle.len();
            count += 1;
        } else {
            output.push(chars[index]);
            index += 1;
        }
    }
    (output, count)
}

fn fill(template: &str, pairs: &[(&str, &str)]) -> String {
    let mut text = template.to_owned();
    for (key, value) in pairs {
        text = text.replace(&format!("{{{key}}}"), value);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::{count_matches, find_at_or_after, find_before, replace_all_matches};

    #[test]
    fn replace_all_removes_markdown_decoration() {
        let (text, count) = replace_all_matches("**粗体** 与 **强调**", "**", "", false);
        assert_eq!(text, "粗体 与 强调");
        assert_eq!(count, 4);
    }

    #[test]
    fn replace_all_respects_case_sensitivity() {
        assert_eq!(replace_all_matches("a A a", "a", "x", true).1, 2);
        assert_eq!(replace_all_matches("a A a", "a", "x", false).1, 3);
    }

    #[test]
    fn replacement_keeps_unicode_char_indices() {
        let (text, count) = replace_all_matches("价格 $5$ 与 $x$", "$", "", false);
        assert_eq!(text, "价格 5 与 x");
        assert_eq!(count, 4);
    }

    #[test]
    fn search_covers_both_directions() {
        let haystack: Vec<char> = "abcabc".chars().collect();
        let needle: Vec<char> = "abc".chars().collect();
        assert_eq!(find_at_or_after(&haystack, &needle, 1, true), Some(3));
        assert_eq!(find_at_or_after(&haystack, &needle, 6, true), None);
        assert_eq!(find_before(&haystack, &needle, 3, true), Some(0));
        assert_eq!(find_before(&haystack, &needle, 0, true), None);
        assert_eq!(count_matches("abcabc", "abc", true), 2);
    }
}
