//! The window shown after a crash (`rumomail --crash-report <file>`), in a
//! process of its own; see [`crate::crash`].
//!
//! It must work whatever broke the app, so it reads neither the database nor
//! the user's settings and themes, and starts none of the app's services.

use crate::app::LaunchOptions;
use crate::crash::{self, Kind, Report};
use crate::theme::{FontOverrides, Theme, radius, space, text};
use crate::ui::components::icon::Assets;
use crate::ui::components::scroll::ScrollArea;
use crate::ui::components::{Button, Icon, IconName};
use gpui::{
    App, Bounds, ClipboardItem, Context, FontWeight, IntoElement, KeyBinding, QuitMode, Render,
    ScrollHandle, SharedString, TitlebarOptions, Window, WindowBounds, WindowOptions, actions, div,
    prelude::*, px, size,
};
use std::path::Path;
use std::process::Command;
use std::sync::Arc;

actions!(crash_screen, [Close]);

const WINDOW: (f32, f32) = (680., 480.);

pub struct CrashScreen {
    report: Report,
    details: SharedString,
    scroll: ScrollHandle,
    copied: bool,
    sent: bool,
    problem: Option<SharedString>,
}

impl CrashScreen {
    pub fn new(report: Report, system: &str) -> Self {
        Self {
            details: report.details(system).into(),
            report,
            scroll: ScrollHandle::new(),
            copied: false,
            sent: false,
            problem: None,
        }
    }

    pub fn send(&mut self, cx: &mut Context<Self>) {
        cx.open_url(&self.report.issue_url(&self.details));
        self.sent = true;
        cx.notify();
    }

    pub fn copy(&mut self, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(self.details.to_string()));
        self.copied = true;
        cx.notify();
    }

    fn reopen(&mut self, cx: &mut Context<Self>) {
        match reopen_app() {
            Ok(()) => cx.quit(),
            Err(error) => {
                self.problem = Some(format!("RumoMail could not be reopened: {error}").into());
                cx.notify();
            }
        }
    }
}

impl Render for CrashScreen {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let (title, body) = match self.report.kind {
            Kind::Startup => (
                "RumoMail couldn\u{2019}t start",
                "Something went wrong while opening RumoMail. If it keeps happening, \
                 a newer version may fix it.",
            ),
            Kind::Crash => (
                "RumoMail quit unexpectedly",
                "Something went wrong and RumoMail had to close. You can reopen it now.",
            ),
        };
        let note: SharedString = match (&self.problem, self.sent) {
            (Some(problem), _) => problem.clone(),
            (None, true) => "Finish in your browser: the report is sent when you submit the \
                             issue there."
                .into(),
            (None, false) => "Send Crash Report opens a public GitHub issue in your browser with \
                              the details above. Check them first; nothing is sent until you \
                              submit it there."
                .into(),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap(space::S4)
            .p(space::S6)
            .bg(theme.background)
            .text_color(theme.text)
            .text_size(text::BASE)
            .font_family(theme.font_ui.clone())
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(space::S3)
                    .child(
                        Icon::new(IconName::Warning)
                            .size(px(28.))
                            .color(theme.warning),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(text::XL)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title),
                            )
                            .child(div().text_color(theme.text_muted).child(body)),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .rounded(radius::MD)
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.surface_raised)
                    .child(
                        ScrollArea::new("crash-details", &self.scroll).child(
                            div()
                                .p(space::S3)
                                .font_family(theme.font_mono.clone())
                                .text_size(text::SM)
                                .child(self.details.clone()),
                        ),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(text::SM)
                    .text_color(if self.problem.is_some() {
                        theme.danger
                    } else {
                        theme.text_muted
                    })
                    .child(note),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(space::S2)
                    .child(
                        Button::new("latest", "Get Latest Version")
                            .ghost()
                            .on_click(|_, _, cx| cx.open_url(crash::LATEST_RELEASE)),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new(
                            "copy",
                            if self.copied {
                                "Copied"
                            } else {
                                "Copy Details"
                            },
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.copy(cx))),
                    )
                    .child(
                        Button::new("reopen", "Reopen RumoMail")
                            .on_click(cx.listener(|this, _, _, cx| this.reopen(cx))),
                    )
                    .child(
                        Button::new("send", "Send Crash Report")
                            .primary()
                            .on_click(cx.listener(|this, _, _, cx| this.send(cx))),
                    ),
            )
    }
}

/// Start RumoMail again the way it was started, without the links it was
/// given: they may be what it crashed on.
fn reopen_app() -> std::io::Result<()> {
    let exe = std::env::current_exe()?;
    // `rumomail --crash-report <file> <the app's arguments>`
    let args = std::env::args()
        .skip(3)
        .filter(|arg| !arg.contains("://") && !arg.starts_with("mailto:"));
    let bundle = exe
        .ancestors()
        .nth(3)
        .filter(|_| cfg!(target_os = "macos") && rumomail_platform::running_from_app_bundle());
    let mut command = match bundle {
        // Through LaunchServices, like a click in the Dock.
        Some(bundle) => {
            let mut open = Command::new("/usr/bin/open");
            open.arg("-n").arg(bundle).arg("--args");
            open
        }
        None => Command::new(&exe),
    };
    command.args(args).spawn().map(drop)
}

/// "macOS 27.2.1 (aarch64)".
fn system() -> String {
    let version = cfg!(target_os = "macos")
        .then(|| {
            Command::new("/usr/bin/sw_vers")
                .arg("-productVersion")
                .output()
        })
        .and_then(Result::ok)
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_owned())
        .unwrap_or_default();
    let os = match std::env::consts::OS {
        "macos" => "macOS",
        "windows" => "Windows",
        other => other,
    };
    format!("{os} {version} ({})", std::env::consts::ARCH).replace("  ", " ")
}

/// Show the report in `file` until the user closes the window.
pub fn run(options: LaunchOptions, file: &Path) {
    let report = crash::read(file);
    std::fs::remove_file(file).ok();
    let system = system();
    gpui_platform::application()
        .with_assets(Assets)
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(move |cx: &mut App| {
            Theme::install(
                Theme::resolve_with_fonts(
                    Arc::new(crate::theme::default_theme()),
                    options.theme_mode(&Default::default(), None),
                    cx.window_appearance(),
                    FontOverrides::default(),
                ),
                cx,
            );
            let keys = if cfg!(target_os = "macos") {
                ["cmd-q", "cmd-w"]
            } else {
                ["ctrl-q", "ctrl-w"]
            };
            cx.bind_keys(keys.map(|key| KeyBinding::new(key, Close, None)));
            cx.on_action(|_: &Close, cx| cx.quit());
            let bounds = Bounds::centered(None, size(px(WINDOW.0), px(WINDOW.1)), cx);
            let window = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(600.), px(360.))),
                    titlebar: Some(TitlebarOptions {
                        title: Some("RumoMail Crash Report".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                move |_, cx| cx.new(|_| CrashScreen::new(report, &system)),
            );
            cx.spawn(async move |cx| match window.await {
                Ok(window) => cx.update(|cx| {
                    cx.activate(true);
                    crate::app::screenshot_and_quit(&options, window.into(), cx);
                }),
                Err(error) => {
                    eprintln!("rumomail: cannot show the crash report: {error:#}");
                    cx.update(|cx| cx.quit());
                }
            })
            .detach();
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    #[gpui::test]
    fn shows_copies_and_sends_the_same_details(cx: &mut TestAppContext) {
        cx.update(|cx| {
            Theme::install(
                Theme::resolve_with_fonts(
                    Arc::new(crate::theme::default_theme()),
                    crate::theme::ThemeMode::Dark,
                    cx.window_appearance(),
                    FontOverrides::default(),
                ),
                cx,
            );
        });
        let report = Report::new(Kind::Startup, "no such table: identities");
        let (screen, cx) =
            cx.add_window_view(|_, _| CrashScreen::new(report.clone(), "macOS 27.2"));
        cx.run_until_parked();
        assert_eq!(cx.opened_url(), None, "nothing is sent by itself");

        screen.update(cx, |screen, cx| screen.copy(cx));
        let copied = cx.read_from_clipboard().and_then(|item| item.text());
        assert_eq!(
            copied.as_deref(),
            Some(report.details("macOS 27.2").as_str())
        );

        screen.update(cx, |screen, cx| screen.send(cx));
        cx.run_until_parked();
        assert_eq!(
            cx.opened_url(),
            Some(report.issue_url(&report.details("macOS 27.2")))
        );
    }
}
