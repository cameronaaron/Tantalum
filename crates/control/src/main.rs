//! Tantalum Control: GPUI window over [`tantalum_control::Model`].
#![forbid(unsafe_code)]

#[cfg(target_os = "macos")]
mod app {
    use std::process::Command;

    use gpui::{
        App, AppContext, Bounds, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, QuitMode, Render,
        SharedString, StatefulInteractiveElement, Styled, TitlebarOptions, Window, WindowBounds, WindowOptions, div,
        px, rgb, size,
    };
    use gpui_platform::application;
    use tantalum_control::{Model, find_app};
    use tantalum_launcher::filters::Category;
    use tantalum_patchset::{FeatureDefault, MacStatus};

    const BG: u32 = 0x0f1115;
    const PANEL: u32 = 0x171a21;
    const BORDER: u32 = 0x262b36;
    const TEXT: u32 = 0xe6e8ee;
    const MUTED: u32 = 0x8a93a6;
    const ACCENT: u32 = 0x5b8cff;
    const ON: u32 = 0x2fbf71;
    const OFF: u32 = 0x3a404d;
    const WARN: u32 = 0xe5a33d;

    struct Control {
        model: Model,
        /// `--smoke`: report the first rendered frame and quit (a launch check for CI).
        smoke: bool,
    }

    fn default_label(d: FeatureDefault) -> &'static str {
        match d {
            FeatureDefault::Enabled => "on",
            FeatureDefault::Disabled => "off",
            FeatureDefault::Conditional => "platform",
        }
    }

    fn heading(title: &str, subtitle: &str) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .mt_4()
            .child(div().text_lg().font_weight(FontWeight::BOLD).text_color(rgb(TEXT)).child(title.to_owned()))
            .child(div().text_sm().text_color(rgb(MUTED)).child(subtitle.to_owned()))
    }

    fn panel() -> gpui::Div {
        div().flex().flex_col().bg(rgb(PANEL)).border_1().border_color(rgb(BORDER)).rounded_md()
    }

    fn button(id: &'static str, label: &str, primary: bool) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .px_3()
            .py_1()
            .rounded_md()
            .cursor_pointer()
            .text_sm()
            .bg(rgb(if primary { ACCENT } else { OFF }))
            .text_color(rgb(TEXT))
            .hover(|s| s.opacity(0.85))
            .child(label.to_owned())
    }

    impl Control {
        fn knob_rows(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
            let mut rows = Vec::new();
            for (i, k) in self.model.knobs.iter().enumerate() {
                let on = k.effective();
                let name = k.name.clone();
                let reset_name = k.name.clone();
                let state = match on {
                    Some(true) => "On",
                    Some(false) => "Off",
                    None => "Platform default",
                };
                let custom = if k.setting.is_some() { " (your choice)" } else { " (Tantalum default)" };
                let mut info = div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(0.0))
                    .gap_1()
                    .child(div().text_color(rgb(TEXT)).font_weight(FontWeight::SEMIBOLD).child(k.name.clone()))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .truncate()
                            .child(format!("{state}{custom} · {}", k.patch)),
                    );
                if let Some(d) = &k.description {
                    info = info.child(div().text_sm().text_color(rgb(MUTED)).child(d.clone()));
                }
                let toggle =
                    switch(format!("toggle-{i}"), on == Some(true)).on_click(cx.listener(move |this, _, _, cx| {
                        this.model.toggle(&name);
                        this.model.status.clear();
                        cx.notify();
                    }));
                let mut controls = div().flex().flex_none().items_center().gap_2().child(toggle);
                if k.setting.is_some() {
                    controls = controls.child(button_dyn(format!("reset-{i}"), "Reset", false).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.model.reset(&reset_name);
                            cx.notify();
                        },
                    )));
                }
                rows.push(
                    div()
                        .flex()
                        .items_center()
                        .gap_4()
                        .p_3()
                        .border_b_1()
                        .border_color(rgb(BORDER))
                        .child(info)
                        .child(controls)
                        .into_any_element(),
                );
            }
            rows
        }
    }

    impl Control {
        /// One panel per category, each list with its switch.
        fn filter_sections(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
            let mut out = Vec::new();
            for category in Category::ALL {
                let lists: Vec<_> =
                    self.model.filters.iter().enumerate().filter(|(_, f)| f.category == category).collect();
                if lists.is_empty() {
                    continue;
                }
                let on = lists.iter().filter(|(_, f)| f.effective()).count();
                out.push(
                    div()
                        .mt_2()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(MUTED))
                        .child(format!("{} · {on} of {} on", category.title(), lists.len()))
                        .into_any_element(),
                );
                let mut rows = panel();
                for (i, f) in lists {
                    let id = f.id.clone();
                    let choice = match f.setting {
                        Some(_) => "your choice",
                        None if f.default_on => "on by default",
                        None => "off by default",
                    };
                    rows = rows.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_4()
                            .px_3()
                            .py_2()
                            .border_b_1()
                            .border_color(rgb(BORDER))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .gap_1()
                                    .child(div().text_sm().text_color(rgb(TEXT)).truncate().child(f.name.clone()))
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(MUTED))
                                            .truncate()
                                            .child(format!("{choice} · {}", f.license)),
                                    )
                                    .child(div().text_xs().text_color(rgb(MUTED)).truncate().child(f.source.clone())),
                            )
                            .child(switch(format!("filter-{i}"), f.effective()).on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.model.toggle_filter(&id);
                                    this.model.status.clear();
                                    cx.notify();
                                },
                            ))),
                    );
                }
                out.push(rows.into_any_element());
            }
            out
        }
    }

    /// An on/off switch.
    fn switch(id: String, on: bool) -> gpui::Stateful<gpui::Div> {
        div()
            .id(SharedString::from(id))
            .flex_none()
            .w(px(44.0))
            .h(px(24.0))
            .rounded_full()
            .cursor_pointer()
            .flex()
            .items_center()
            .px(px(3.0))
            .bg(rgb(if on { ON } else { OFF }))
            .when_on(on)
            .child(div().size(px(18.0)).rounded_full().bg(rgb(TEXT)))
    }

    fn button_dyn(id: String, label: &str, primary: bool) -> gpui::Stateful<gpui::Div> {
        div()
            .id(SharedString::from(id))
            .px_3()
            .py_1()
            .rounded_md()
            .cursor_pointer()
            .text_sm()
            .bg(rgb(if primary { ACCENT } else { OFF }))
            .text_color(rgb(TEXT))
            .child(label.to_owned())
    }

    /// Moves the toggle's knob to the right when on.
    trait WhenOn {
        #[must_use]
        fn when_on(self, on: bool) -> Self;
    }

    impl WhenOn for gpui::Stateful<gpui::Div> {
        fn when_on(self, on: bool) -> Self {
            if on { self.justify_end() } else { self.justify_start() }
        }
    }

    impl Render for Control {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            if self.smoke {
                self.smoke = false;
                let (knobs, baseline, port) =
                    (self.model.knobs.len(), self.model.baseline.len(), self.model.port.len());
                let lists = self.model.filters.len();
                // GPUI built without its `font-kit` feature lays text out but
                // draws none, and only logs a warning; no fonts means that.
                let fonts = cx.text_system().all_font_names().len();
                window.on_next_frame(move |_, cx| {
                    println!(
                        "tantalum-control: rendered {knobs} settings, {lists} filter lists, {baseline} baseline rows, {port} port rows with {fonts} fonts"
                    );
                    if fonts == 0 {
                        eprintln!("tantalum-control: no fonts, so no text is drawn");
                        std::process::exit(1);
                    }
                    cx.quit();
                });
            }
            let home = std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_default();
            let app = find_app(&home);

            let save = button("save", if self.model.dirty { "Save changes" } else { "Saved" }, self.model.dirty)
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Err(e) = this.model.save() {
                        this.model.status = format!("Could not save: {e}");
                    }
                    cx.notify();
                }));
            let launch_label = if app.is_some() { "Open Tantalum" } else { "Tantalum.app not installed" };
            let launch_app = app.clone();
            let launch = button("launch", launch_label, false).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(app) = &launch_app {
                    this.model.status = match Command::new("/usr/bin/open").arg(app).status() {
                        Ok(s) if s.success() => "Opened Tantalum.".into(),
                        Ok(s) => format!("open exited with {s}"),
                        Err(e) => format!("open: {e}"),
                    };
                    cx.notify();
                }
            }));

            let mut warnings = div().flex().flex_col().gap_1();
            for w in &self.model.warnings {
                warnings = warnings.child(div().text_sm().text_color(rgb(WARN)).child(format!("⚠ {w}")));
            }

            let baseline = self.model.baseline.iter().map(|b| {
                div()
                    .flex()
                    .gap_3()
                    .px_3()
                    .py_1()
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .text_sm()
                    .child(div().flex_1().text_color(rgb(TEXT)).child(b.name.clone()))
                    .child(div().text_color(rgb(MUTED)).child(format!(
                        "{} → {}",
                        default_label(b.upstream),
                        default_label(b.trivalent)
                    )))
            });

            let port = self.model.port.iter().map(|r| {
                let (label, color) = match r.status {
                    MacStatus::LinuxOnly => ("Linux-only", MUTED),
                    MacStatus::Partial => ("Partial", WARN),
                    MacStatus::Skip => ("Skipped", OFF),
                };
                let mut row = div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_3()
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(div().text_xs().px_2().rounded_md().bg(rgb(color)).text_color(rgb(BG)).child(label))
                            .child(div().text_sm().text_color(rgb(TEXT)).child(r.path.clone())),
                    )
                    .child(div().text_sm().text_color(rgb(MUTED)).child(r.note.clone()));
                if let Some(eq) = &r.macos_equivalent {
                    row = row.child(div().text_sm().text_color(rgb(TEXT)).child(format!("On macOS: {eq}")));
                }
                row
            });

            let system = if self.model.system_files.is_empty() {
                "No system configuration; Tantalum's defaults apply.".to_owned()
            } else {
                let list: Vec<String> = self.model.system_files.iter().map(|p| p.display().to_string()).collect();
                format!("System configuration in effect: {}", list.join(", "))
            };

            div()
                .id("root")
                .size_full()
                .bg(rgb(BG))
                .text_color(rgb(TEXT))
                .overflow_y_scroll()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .p_6()
                        .max_w(px(900.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_3()
                                .child(div().flex_1().text_2xl().font_weight(FontWeight::BOLD).child("Tantalum Control"))
                                .child(launch)
                                .child(save),
                        )
                        .child(div().text_sm().text_color(rgb(MUTED)).child(self.model.status.clone()))
                        .child(div().text_sm().text_color(rgb(MUTED)).child(system))
                        .child(warnings)
                        .child(heading(
                            "Your settings",
                            "Knobs added by Trivalent's patches. The launcher applies them at the next start.",
                        ))
                        .child(panel().children(self.knob_rows(cx)))
                        .child(heading(
                            "Ad and tracker blocking",
                            &blocking_subtitle(&self.model),
                        ))
                        .children(self.filter_sections(cx))
                        .children((self.model.filters.iter().any(|f| f.setting.is_some())).then(|| {
                            div().flex().mt_1().child(button("reset-filters", "Back to the default lists", false).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.model.reset_filters();
                                    cx.notify();
                                }),
                            ))
                        }))
                        .child(heading(
                            "Hardened baseline",
                            "Upstream defaults Tantalum changes (upstream → Tantalum). Only the root-owned system configuration can override these.",
                        ))
                        .child(panel().children(baseline))
                        .child(heading(
                            "macOS port",
                            "Patches whose effect differs on macOS. Every other patch applies unchanged.",
                        ))
                        .child(panel().children(port)),
                )
        }
    }

    fn blocking_subtitle(model: &Model) -> String {
        if model.filters.is_empty() {
            return "Install Tantalum.app to choose its filter lists.".into();
        }
        let (on, all) = model.filters_on();
        format!(
            "{on} of the {all} lists the app carries are on. Changes apply the next time Trivalent starts: \
             the launcher compiles your choice into your profile. Blocking is by network request; \
             element hiding rules are not applied by this Chromium version."
        )
    }

    pub fn main() {
        let smoke = std::env::args().skip(1).any(|a| a == "--smoke");
        application().with_quit_mode(QuitMode::LastWindowClosed).run(move |cx: &mut App| {
            let bounds = Bounds::centered(None, size(px(920.0), px(760.0)), cx);
            let opening = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(TitlebarOptions { title: Some("Tantalum Control".into()), ..Default::default() }),
                    ..Default::default()
                },
                move |_, cx| cx.new(|_| Control { model: Model::load_default(), smoke }),
            );
            cx.spawn(async move |_| {
                if let Err(e) = opening.await {
                    eprintln!("tantalum-control: could not open a window: {e:#}");
                    std::process::exit(1);
                }
            })
            .detach();
            cx.activate(true);
        });
    }
}

/// `--import-from <browser>`: writes that browser's bookmarks (and Arc's
/// spaces) to a bookmarks file in ~/Downloads, for Bookmarks > Import
/// Bookmarks and Settings > Bookmarks HTML File.
fn import_from(name: &str) -> Result<String, String> {
    use tantalum_import::browsers::{SOURCES, collect, to_bookmarks_html};
    let source = SOURCES.iter().find(|s| s.name.eq_ignore_ascii_case(name)).ok_or_else(|| {
        let names: Vec<_> = SOURCES.iter().map(|s| s.name).collect();
        format!("unknown browser {name:?}; one of: {}", names.join(", "))
    })?;
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from).ok_or("HOME is not set")?;
    let nodes = collect(&home, source).map_err(|e| e.to_string())?;
    if nodes.is_empty() {
        return Err(format!("found no bookmarks from {}", source.name));
    }
    let out = home.join("Downloads").join(format!("Tantalum import from {}.html", source.name));
    std::fs::write(&out, to_bookmarks_html(source.name, &nodes)).map_err(|e| format!("{}: {e}", out.display()))?;
    Ok(format!(
        "wrote {}; in Tantalum choose Bookmarks > Import Bookmarks and Settings > Bookmarks HTML File",
        out.display()
    ))
}

/// Handles command-line modes; `None` means open the window.
fn command_line() -> Option<std::process::ExitCode> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let i = args.iter().position(|a| a == "--import-from")?;
    Some(match args.get(i + 1).map(|n| import_from(n)) {
        Some(Ok(m)) => {
            println!("{m}");
            std::process::ExitCode::SUCCESS
        }
        Some(Err(e)) => {
            eprintln!("tantalum-control: {e}");
            std::process::ExitCode::FAILURE
        }
        None => {
            eprintln!("tantalum-control: --import-from needs a browser name");
            std::process::ExitCode::FAILURE
        }
    })
}

#[cfg(target_os = "macos")]
fn main() -> std::process::ExitCode {
    if let Some(code) = command_line() {
        return code;
    }
    app::main();
    std::process::ExitCode::SUCCESS
}

#[cfg(not(target_os = "macos"))]
fn main() -> std::process::ExitCode {
    if let Some(code) = command_line() {
        return code;
    }
    eprintln!("tantalum-control is the macOS port's settings app; it has no window on this platform");
    std::process::ExitCode::FAILURE
}
