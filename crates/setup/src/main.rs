//! Whisperstream Setup: one file that installs, repairs or removes Whisperstream, with a window
//! drawn with Rune. `--quiet` installs (or with `--uninstall`, removes) without the window;
//! `--uninstall` opens it at the remove step, as Windows' Settings, Apps does.

#![cfg_attr(windows, windows_subsystem = "windows")]

mod install;

use std::path::PathBuf;

use rune::{AppHandle, AppSpec, Cx, El, Key, KeyEvent, TextStyle, Tx, col, el, icon, row, spacer, text};
use rune_kit::{Button, ButtonVariant, Checkbox, Kit, Progress};
use rune_theme_opencode::icons as oc;

use install::{Installed, Options};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Install,
    Uninstall,
}

#[derive(Clone, Debug, PartialEq)]
enum Step {
    /// Not installed yet: options, then Install.
    Welcome,
    /// Already installed: reinstall (update or repair) or remove.
    Maintain,
    /// Asked to remove (from Settings, Apps): confirm.
    ConfirmRemove,
    Working { action: Action, progress: f32, status: String },
    Done(Action),
    Failed { action: Action, error: String },
}

struct Setup {
    step: Step,
    existing: Option<Installed>,
    location: PathBuf,
    autostart: bool,
    launch: bool,
    remove_data: bool,
    handle: Option<AppHandle<Setup>>,
}

const TITLE: TextStyle = TextStyle::new(17.0, 640.0).lh(24.0);

fn init() -> Setup {
    let existing = install::existing();
    let uninstalling = rune::extra_args().iter().any(|a| a == "--uninstall");
    let step = match (&existing, uninstalling) {
        (Some(_), true) => Step::ConfirmRemove,
        (Some(_), false) => Step::Maintain,
        (None, _) => Step::Welcome,
    };
    Setup {
        step,
        location: install::default_location(),
        existing,
        autostart: true,
        launch: true,
        remove_data: false,
        handle: None,
    }
}

impl Setup {
    fn start(&mut self, action: Action) {
        let Some(handle) = self.handle.clone() else { return };
        self.step = Step::Working {
            action,
            progress: 0.0,
            status: if action == Action::Install { "Starting…" } else { "Removing…" }.into(),
        };
        let (location, opts, launch, data) = (self.location.clone(), Options { autostart: self.autostart }, self.launch, self.remove_data);
        std::thread::spawn(move || {
            let report = {
                let handle = handle.clone();
                move |progress: f32, status: &str| {
                    let status = status.to_string();
                    handle.update(move |s: &mut Setup, _| {
                        if let Step::Working { progress: p, status: st, .. } = &mut s.step {
                            *p = progress;
                            *st = status;
                        }
                    });
                }
            };
            let result = match action {
                Action::Install => install::install(&location, opts, &report).and_then(|_| if launch { install::launch(&location) } else { Ok(()) }),
                Action::Uninstall => install::uninstall(&location, data, &report),
            };
            handle.update(move |s: &mut Setup, _| {
                s.step = match result {
                    Ok(()) => {
                        s.existing = install::existing();
                        Step::Done(action)
                    }
                    Err(e) => Step::Failed { action, error: format!("{e:#}") },
                }
            });
        });
    }

    fn busy(&self) -> bool {
        matches!(self.step, Step::Working { .. })
    }
}

fn on_key(s: &mut Setup, key: &KeyEvent, tx: &mut Tx) -> bool {
    let close = key.key == Key::Escape || key.is_command('w') || key.is_command('q');
    if close && !s.busy() {
        tx.quit();
        return true;
    }
    false
}

fn on_close(s: &mut Setup, tx: &mut Tx) {
    if let Step::Done(Action::Uninstall) = s.step {
        install::finish_uninstall(&s.location);
    }
    tx.quit();
}

/// The app's mark: five rounded bars, as on its tray icon.
fn mark(k: &Kit) -> El {
    let heights = [10.0, 22.0, 30.0, 18.0, 12.0];
    let mut bars = row().key("mark-bars").gap(3.0).center_y();
    for (i, h) in heights.into_iter().enumerate() {
        bars = bars.child(el().key(format!("bar{i}")).size(4.0, h).radius(2.0).fill(k.c.bg_base));
    }
    row().key("mark").role("img").label("Whisperstream").size(52.0, 52.0).radius(12.0).fill(k.c.text_base).center().child(bars)
}

fn heading(s: &Setup) -> (String, String) {
    let version = install::VERSION;
    match &s.step {
        Step::Welcome => (format!("Install Whisperstream {version}"), "Hold a shortcut, speak, and your words are typed into any app.".into()),
        Step::Maintain => {
            let had = s.existing.as_ref().and_then(|i| i.version.clone()).unwrap_or_else(|| "an earlier version".into());
            (
                "Whisperstream is installed".into(),
                if had == version { format!("Version {version} is installed. Reinstall it, or remove it.") } else { format!("You have {had}. Update to {version}, or remove it.") },
            )
        }
        Step::ConfirmRemove => ("Remove Whisperstream?".into(), "The app, its shortcut and start at login are removed.".into()),
        Step::Working { action: Action::Install, .. } => ("Installing…".into(), "This takes a few seconds.".into()),
        Step::Working { action: Action::Uninstall, .. } => ("Removing…".into(), "This takes a few seconds.".into()),
        Step::Done(Action::Install) => ("Whisperstream is ready".into(), done_hint()),
        Step::Done(Action::Uninstall) => ("Whisperstream was removed".into(), "Thanks for trying it.".into()),
        Step::Failed { action: Action::Install, .. } => ("Installation didn't finish".into(), "The reason is below. Running Setup again is safe.".into()),
        Step::Failed { action: Action::Uninstall, .. } => ("Removal didn't finish".into(), "The reason is below.".into()),
    }
}

fn done_hint() -> String {
    if cfg!(target_os = "macos") {
        "Look for the waveform in the menu bar. Hold ⌥Space and speak. macOS asks for the microphone the first time, and pasting needs Accessibility.".into()
    } else {
        "Look for the waveform in the notification area. Hold Ctrl+Alt+Space and speak. Add your API key in Settings first.".into()
    }
}

fn option(k: &Kit, id: &'static str, label: &str, desc: &str, on: bool, flip: fn(&mut Setup)) -> El {
    Checkbox::new(on).label(label).description(desc).on_toggle(flip).build(k).key(id)
}

fn body(s: &Setup, k: &Kit) -> El {
    let c = &k.c;
    let place = |label: &str| {
        col()
            .key("location")
            .gap(2.0)
            .child(text(label).key("label").font(k.ty.ui_medium).color(c.text_base))
            .child(text(s.location.display().to_string()).key("path").font(k.ty.ui).color(c.text_muted).truncate_head())
    };
    match &s.step {
        Step::Welcome | Step::Maintain => col()
            .key("options")
            .w_full()
            .gap(14.0)
            .child(place("Installs to"))
            .child(option(k, "autostart", "Start at login", "Whisperstream waits in the background for your shortcut.", s.autostart, |s| s.autostart = !s.autostart))
            .child(option(k, "launch", "Open Whisperstream when done", "", s.launch, |s| s.launch = !s.launch)),
        Step::ConfirmRemove => col()
            .key("options")
            .w_full()
            .gap(14.0)
            .child(place("Removes"))
            .child(option(
                k,
                "remove-data",
                "Also remove my settings and API keys",
                "Leave this off to keep them for a later install.",
                s.remove_data,
                |s| s.remove_data = !s.remove_data,
            )),
        Step::Working { progress, status, .. } => col()
            .key("working")
            .w_full()
            .gap(10.0)
            .child(Progress::new(Some(*progress)).label("Progress").build(k).key("progress"))
            .child(text(status.clone()).key("status").role("status").live_region(rune::LiveRegion::Polite).font(k.ty.ui).color(c.text_muted)),
        Step::Done(_) => row()
            .key("done")
            .w_full()
            .gap(8.0)
            .center_y()
            .child(icon(&oc::CIRCLE_CHECK, 18.0).key("ok").color(c.icon_base))
            .child(text(if s.existing.is_some() { s.location.display().to_string() } else { "Done.".into() }).key("where").font(k.ty.ui).color(c.text_muted).truncate_head()),
        Step::Failed { error, .. } => row()
            .key("failed")
            .role("alert")
            .label(error.clone())
            .live_region(rune::LiveRegion::Assertive)
            .w_full()
            .gap(8.0)
            .padding(12.0)
            .radius(8.0)
            .fill(c.layer_01)
            .border(0.5, c.border_muted)
            .child(icon(&oc::WARNING, 18.0).key("warn").color(c.icon_base))
            .child(text(error.clone()).key("error").font(k.ty.ui).color(c.text_base).wrap().shrink()),
    }
}

fn buttons(s: &Setup, k: &Kit) -> El {
    let close = |label: &str, variant| Button::new(label).variant(variant).on_press_tx(|s: &mut Setup, tx: &mut Tx| on_close(s, tx)).build(k).key("close");
    let mut bar = row().key("buttons").w_full().gap(8.0).center_y().child(spacer());
    match &s.step {
        Step::Welcome => {
            bar = bar
                .child(close("Cancel", ButtonVariant::Neutral))
                .child(Button::new("Install").variant(ButtonVariant::Contrast).on_press(|s: &mut Setup| s.start(Action::Install)).build(k).key("install"));
        }
        Step::Maintain => {
            let same = s.existing.as_ref().and_then(|i| i.version.as_deref()) == Some(install::VERSION);
            bar = row()
                .key("buttons")
                .w_full()
                .gap(8.0)
                .center_y()
                .child(Button::new("Remove…").variant(ButtonVariant::Ghost).on_press(|s: &mut Setup| s.step = Step::ConfirmRemove).build(k).key("remove"))
                .child(spacer())
                .child(close("Cancel", ButtonVariant::Neutral))
                .child(
                    Button::new(if same { "Reinstall" } else { "Update" })
                        .variant(ButtonVariant::Contrast)
                        .on_press(|s: &mut Setup| s.start(Action::Install))
                        .build(k)
                        .key("install"),
                );
        }
        Step::ConfirmRemove => {
            bar = bar.child(close("Cancel", ButtonVariant::Neutral)).child(
                Button::new("Remove").variant(ButtonVariant::Contrast).on_press(|s: &mut Setup| s.start(Action::Uninstall)).build(k).key("confirm-remove"),
            );
        }
        Step::Working { .. } => {
            bar = bar.child(Button::new("Close").variant(ButtonVariant::Neutral).disabled(true).build(k).key("close"));
        }
        Step::Done(_) => bar = bar.child(close("Close", ButtonVariant::Contrast)),
        Step::Failed { action, .. } => {
            let action = *action;
            bar = bar
                .child(close("Close", ButtonVariant::Neutral))
                .child(Button::new("Try again").variant(ButtonVariant::Contrast).on_press(move |s: &mut Setup| s.start(action)).build(k).key("retry"));
        }
    }
    bar
}

fn view(s: &Setup, cx: &mut Cx<Setup>) -> El {
    let k = rune_theme_opencode::kit(cx.system_dark());
    let hair = 1.0 / cx.env().scale;
    let (title, desc) = heading(s);
    let top = row()
        .key("top")
        .w_full()
        .gap(16.0)
        .center_y()
        .child(mark(k))
        .child(
            col()
                .key("heading")
                .grow(1.0)
                .shrink()
                .gap(2.0)
                .child(text(title).key("title").role("heading").font(TITLE).color(k.c.text_base))
                .child(text(desc).key("desc").font(k.ty.ui).color(k.c.text_muted).wrap()),
        );
    let page = col()
        .key("window")
        .w_full()
        .h_full()
        .fill(k.c.bg_base)
        .child(col().key("main").w_full().grow(1.0).min_h(0.0).px(32.0).pt(32.0).gap(26.0).child(top).child(body(s, k)))
        .child(el().key("footer-edge").h(hair).w_full().fill(k.c.border_base))
        .child(row().key("footer").w_full().px(32.0).py(14.0).child(buttons(s, k)));
    rune_kit::root(page, Vec::new())
}

/// `--quiet`: no window; the result is the exit code (and a line on standard error).
fn quiet(uninstall: bool) -> i32 {
    let report = |_: f32, _: &str| {};
    let location = install::default_location();
    let result = if uninstall {
        install::uninstall(&location, false, &report).map(|()| install::finish_uninstall(&location))
    } else {
        install::install(&location, Options { autostart: true }, &report).map(|_| ())
    };
    match result {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("whisperstream-setup: {e:#}");
            1
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |flag: &str| args.iter().any(|a| a == flag);
    if has("--quiet") {
        #[cfg(windows)]
        // SAFETY: attaching to the parent's console has no preconditions; failure means there is none.
        unsafe {
            let _ = windows::Win32::System::Console::AttachConsole(windows::Win32::System::Console::ATTACH_PARENT_PROCESS);
        }
        std::process::exit(quiet(has("--uninstall")));
    }
    let app = rune::App::new(AppSpec {
        title: "Whisperstream Setup",
        size: (560.0, 360.0),
        min_size: Some((480.0, 340.0)),
        init,
        view,
        scenes: &[
            ("welcome", |s| s.step = Step::Welcome),
            ("maintain", |s| {
                s.existing = Some(Installed { location: s.location.clone(), version: Some("0.1.0".into()) });
                s.step = Step::Maintain;
            }),
            ("remove", |s| s.step = Step::ConfirmRemove),
            ("working", |s| s.step = Step::Working { action: Action::Install, progress: 0.55, status: "Adding the uninstaller…".into() }),
            ("done", |s| {
                s.existing = Some(Installed { location: s.location.clone(), version: Some(install::VERSION.into()) });
                s.step = Step::Done(Action::Install);
            }),
            ("failed", |s| {
                s.step = Step::Failed { action: Action::Install, error: "This copy of the installer was built without the app inside. Build it with `cargo xtask dist`.".into() }
            }),
        ],
        fonts: rune_theme_opencode::FONTS,
        families: rune_theme_opencode::FAMILIES,
        setup: None,
        poll: None,
        on_key: Some(on_key),
    })
    .on_close(on_close);
    let me = app.handle();
    app.handle().update(move |s: &mut Setup, _| s.handle = Some(me));
    app.run();
}
