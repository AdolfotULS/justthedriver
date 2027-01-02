use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc,
        mpsc::{Receiver, Sender, channel},
    },
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, bail, ensure};
use eframe::{
    CreationContext, NativeOptions,
    egui::{
        self, Align, Align2, Button, Checkbox, Color32, ComboBox, Context, CornerRadius, FontData,
        FontDefinitions, FontFamily, FontId, Frame, Grid, IconData, Layout, Margin, Modal, Panel,
        PopupCloseBehavior, Rect, Response, RichText, ScrollArea, Sense, Stroke, StrokeKind,
        TextEdit, TextWrapMode, Theme, Ui, ViewportBuilder, ViewportCommand, accesskit::Live, pos2,
        vec2,
    },
    egui_wgpu::{WgpuSetup, WgpuSetupCreateNew},
};
use wgpu::rwh::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::{
    Foundation::RECT,
    UI::{
        HiDpi::GetDpiForSystem,
        WindowsAndMessaging::{SPI_GETWORKAREA, SystemParametersInfoW},
    },
};

use crate::{
    archive::Package,
    bundle,
    catalog::{Catalog, Driver, Product, REPOSITORY},
    choices::Choices,
    components::{Policy, Profile, Rules},
    console, drop, folders,
    gpu::{self, Gpu},
    inf::{self, Hardware, Model},
    install,
    machine::{self, Updates},
    manifest::InstallerOptions,
    programs::Programs,
    progress::Progress,
    registry::Root,
    resign,
    slim::{self, Prepared},
    storage,
    tweaks::{self, InterruptPolicy, InterruptPriority, Interrupts, Tweak},
};

const TITLE: &str = concat!("JustTheDriver v", env!("CARGO_PKG_VERSION"));
const WINDOW: egui::Vec2 = vec2(566.0, 650.0);
pub const DRIVERS_FOLDER: &str = "JustTheDriver-drivers";
const RECENT_DRIVERS: usize = 10;
const MAX_DRIVERS: u8 = 100;
const CONTROL_PANEL: &str = "control-panel";
const CONTROL_PANEL_INFO: &str = "The original NVIDIA Control Panel, without the NVIDIA App or \
     the Microsoft Store. It comes with the driver and appears the next time you sign in.\n\n\
     Recommended leaves it out because NVIDIA no longer enables it on many cards. Select it if you \
     prefer it to the NVIDIA App.";
const UNKNOWN_FOLDER: &str = "folder:";
const UNKNOWN_INFO: &str = "This part of the package is new and JustTheDriver does not know what it \
     does. Keep it if you are not sure.";
const UNKNOWN_FOUND: &str = "This driver has parts that JustTheDriver does not know. They are at the \
     end of the list, selected. Clear the ones you do not want and press Next.";

const DAILY_CHECK: &str = "New drivers are checked once a day.";
const SIGNATURE_WARNING: &str = "This change breaks the Microsoft signature. The driver is signed \
     on this computer, and Windows will trust a certificate created only for it. Some games with \
     anti-cheat may reject it.";

const LINE: Color32 = Color32::from_rgb(208, 208, 208);
const FOOTER: Color32 = Color32::from_rgb(243, 247, 252);
const BUTTON: Color32 = Color32::from_rgb(221, 221, 221);
const ACCENT: Color32 = Color32::from_rgb(0, 120, 215);
const GREEN: Color32 = Color32::from_rgb(6, 176, 37);
const GRAY: Color32 = Color32::from_rgb(110, 110, 110);
const RED: Color32 = Color32::from_rgb(180, 30, 30);

struct TweakRow {
    tweak: Tweak,
    text: &'static str,
    info: &'static str,
    help: &'static str,
}

const TWEAKS: [TweakRow; 3] = [
    TweakRow {
        tweak: Tweak::DlssIndicator,
        text: "Enable DLSS indicator",
        info: "Shows in games which DLSS version is in use.",
        help: "",
    },
    TweakRow {
        tweak: Tweak::DisableMpo,
        text: "Disable Multiplane Overlay (MPO)",
        info: "Can fix flickering or stuttering on the desktop.",
        help: "",
    },
    TweakRow {
        tweak: Tweak::DisableAnsel,
        text: "Disable Ansel",
        info: "Turns off NVIDIA's in-game screenshot tool.",
        help: "",
    },
];

const TELEMETRY_HELP: &str = "https://www.nvidia.com/en-us/about-nvidia/privacy-policy/";
const POLICY_HELP: &str =
    "https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/wdm/ne-wdm-_irq_device_policy";
const PRIORITY_HELP: &str =
    "https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/wdm/ne-wdm-_irq_priority";

const EXPERT_TWEAKS: [TweakRow; 4] = [
    TweakRow {
        tweak: Tweak::ManualContainer,
        text: "Do not start NVIDIA Display Container with Windows",
        info: "The classic Control Panel does not open while this service is stopped.",
        help: "",
    },
    TweakRow {
        tweak: Tweak::AudioAlwaysOn,
        text: "Keep HDMI audio awake",
        info: "Stops the start of sounds from being cut off. Uses slightly more power.",
        help: "https://learn.microsoft.com/en-us/windows-hardware/drivers/audio/portcls-registry-power-settings",
    },
    TweakRow {
        tweak: Tweak::DisableHdcp,
        text: "Disable HDCP",
        info: "Netflix and other protected services may lose high quality video.",
        help: "https://www.digital-cp.com/",
    },
    TweakRow {
        tweak: Tweak::MessageInterrupts,
        text: "Use message signaled interrupts (MSI)",
        info: "Many cards already use them.",
        help: "https://learn.microsoft.com/en-us/windows-hardware/drivers/kernel/enabling-message-signaled-interrupts-in-the-registry",
    },
];

const POLICIES: [(InterruptPolicy, &str); 6] = [
    (InterruptPolicy::Default, "Default"),
    (InterruptPolicy::AllCloseProcessors, "All Close Processors"),
    (InterruptPolicy::OneCloseProcessor, "One Close Processor"),
    (InterruptPolicy::AllProcessors, "All Processors in Machine"),
    (InterruptPolicy::SpecifiedProcessors, "Specified Processors"),
    (
        InterruptPolicy::SpreadAcrossProcessors,
        "Spread Across All Processors",
    ),
];

const PRIORITIES: [(InterruptPriority, &str); 4] = [
    (InterruptPriority::Default, "Default"),
    (InterruptPriority::Low, "Low"),
    (InterruptPriority::Normal, "Normal"),
    (InterruptPriority::High, "High"),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Driver,
    Components,
    Preparing,
    Tweaks,
    Ready,
    Saving,
    Installing,
    Finished,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Origin {
    Best,
    Manual,
    File,
    Program,
}

enum Source {
    Online(Driver),
    File(PathBuf),
}

enum Message {
    Drivers {
        studio: bool,
        card: Option<Product>,
        result: Result<Vec<Driver>>,
    },
    Products(Result<Vec<Product>>),
    NewProgram(String),
    Prepared(Result<Preparation>),
    /// What to say about a copy that was made.
    Saved(Result<String>),
    Dropped(Vec<PathBuf>),
    Log(String),
    Installed(Result<()>),
}

enum Preparation {
    Ready(Prepared),
    /// Folders that the rules do not know and the user has not seen yet.
    Unknown(Vec<String>),
}

struct App {
    page: Page,
    folder: PathBuf,
    gpus: Vec<Gpu>,
    rules: Arc<Rules>,
    sender: Sender<Message>,
    receiver: Receiver<Message>,
    origin: Origin,
    studio: bool,
    show_all: bool,
    /// Another card to look for drivers, instead of the one in this computer.
    card: Option<Product>,
    /// The cards of the NVIDIA list, or `None` while they are not needed.
    products: Option<Vec<Product>>,
    product_filter: String,
    /// A published version of this program that is newer than this one.
    new_program: Option<String>,
    drivers: Option<Result<Vec<Driver>, String>>,
    version: usize,
    file: String,
    kept: BTreeSet<String>,
    /// Folders of the package that the rules do not know, and whether they are kept.
    unknown: BTreeMap<String, bool>,
    described: Option<String>,
    choices: Choices,
    previous: Option<Choices>,
    expert: bool,
    template_filter: String,
    choosing_processors: bool,
    studio_driver: Option<bool>,
    safe_mode: bool,
    /// Whether the DLSS indicator is on in this computer.
    dlss_indicator: bool,
    progress: Arc<Progress>,
    speed: Speed,
    prepared: Option<Arc<Prepared>>,
    restart_pending: bool,
    can_undo: bool,
    can_distrust: bool,
    installed: bool,
    /// The installed copy is another one, which the one in use can replace.
    other_copy: bool,
    updates: bool,
    log: Vec<String>,
    error: Option<String>,
    notice: Option<String>,
    closing: bool,
}

struct Speed {
    since: Instant,
    done: u64,
    per_second: u64,
}

impl Speed {
    fn new() -> Self {
        Self {
            since: Instant::now(),
            done: 0,
            per_second: 0,
        }
    }

    fn update(&mut self, done: u64) -> u64 {
        let elapsed = self.since.elapsed();
        if done < self.done {
            *self = Self {
                done,
                ..Self::new()
            };
        } else if elapsed > Duration::from_millis(500) {
            self.per_second = ((done - self.done) as f64 / elapsed.as_secs_f64()) as u64;
            self.since = Instant::now();
            self.done = done;
        }
        self.per_second
    }
}

pub fn run() -> eframe::Result {
    let (position, size) = placement();
    let mut options = NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title(TITLE)
            .with_position(position)
            .with_inner_size(size)
            .with_resizable(false)
            .with_maximize_button(false)
            .with_drag_and_drop(false)
            .with_icon(icon()),
        ..Default::default()
    };
    options.wgpu_options.wgpu_setup = software_rendering();
    eframe::run_native(
        "JustTheDriver",
        options,
        Box::new(|creation: &CreationContext| {
            set_style(&creation.egui_ctx);
            let mut app = App::new(program_folder()?, gpu::detect())?;
            app.load_drivers(&creation.egui_ctx);
            app.look_for_new_program(&creation.egui_ctx);
            app.accept_files(creation);
            app.error = install::check_isolation()
                .and_then(|()| install::recover())
                .err()
                .map(|error| format!("{error:#}"));
            Ok(Box::new(app))
        }),
    )
}

/// Drawing with the processor keeps the window alive while the graphics driver is replaced.
fn software_rendering() -> WgpuSetup {
    WgpuSetup::CreateNew(WgpuSetupCreateNew {
        native_adapter_selector: Some(Arc::new(|adapters, _| {
            adapters
                .iter()
                .find(|adapter| adapter.get_info().device_type == wgpu::DeviceType::Cpu)
                .or(adapters.first())
                .cloned()
                .ok_or_else(|| "Windows offers no Direct3D 12 device".to_owned())
        })),
        ..WgpuSetupCreateNew::without_display_handle()
    })
}

/// Where the window goes: in the middle of what the taskbar leaves free, and never taller than it.
fn placement() -> (egui::Pos2, egui::Vec2) {
    let mut area = RECT::default();
    let pointer = (&raw mut area).cast();
    unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, pointer, 0) };
    // Both functions use the same units, so the scale of the screen does not matter.
    let scale = unsafe { GetDpiForSystem() }.max(96) as f32 / 96.0;
    let [left, top, right, bottom] =
        [area.left, area.top, area.right, area.bottom].map(|side| side as f32 / scale);
    place(Rect::from_min_max(pos2(left, top), pos2(right, bottom)))
}

fn place(free: Rect) -> (egui::Pos2, egui::Vec2) {
    const BORDERS: egui::Vec2 = vec2(16.0, 40.0);
    if !free.is_positive() {
        return (pos2(0.0, 0.0), WINDOW);
    }
    let size = vec2(WINDOW.x, WINDOW.y.min(free.height() - BORDERS.y));
    let margin = ((free.size() - size - BORDERS) / 2.0).max(egui::Vec2::ZERO);
    (free.min + margin, size)
}

fn program_folder() -> Result<PathBuf> {
    let program = std::env::current_exe()?;
    Ok(program
        .parent()
        .context("could not find the program folder")?
        .to_owned())
}

impl eframe::App for App {
    /// Runs also while the window is minimized or covered, when `ui` does not.
    fn logic(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        self.tick(ctx);
    }

    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        self.show(ui);
    }
}

impl App {
    fn new(folder: PathBuf, gpus: Vec<Gpu>) -> Result<Self> {
        let mut rules = Rules::embedded()?;
        rules.laptop = gpus.iter().any(Gpu::is_laptop);
        let kept = rules
            .select(Profile::Recommended, &[], &[])?
            .ids()
            .collect();
        let (previous, problem) = match Choices::load(&folder) {
            Ok(previous) => (previous, None),
            Err(error) => (
                None,
                Some(format!("The previous settings cannot be used: {error:#}")),
            ),
        };
        let updates = Updates::read(&Root::machine());
        let (sender, receiver) = channel();
        let mut app = Self {
            page: Page::Driver,
            folder,
            gpus,
            rules: Arc::new(rules),
            sender,
            receiver,
            origin: Origin::Best,
            studio: updates == Updates::Studio,
            show_all: false,
            card: None,
            products: None,
            product_filter: String::new(),
            new_program: None,
            drivers: None,
            version: 0,
            file: String::new(),
            kept,
            unknown: BTreeMap::new(),
            described: None,
            choices: Choices {
                options: InstallerOptions {
                    quiet: true,
                    ..Default::default()
                },
                ..Default::default()
            },
            previous,
            expert: false,
            template_filter: String::new(),
            choosing_processors: false,
            studio_driver: gpu::has_studio_driver(),
            safe_mode: install::is_safe_mode(),
            dlss_indicator: tweaks::shows_dlss_indicator(&Root::machine()),
            progress: Arc::default(),
            speed: Speed::new(),
            prepared: None,
            restart_pending: false,
            can_undo: tweaks::can_undo(&Root::machine()),
            can_distrust: resign::has_trusted(&Root::machine()),
            installed: machine::is_installed(),
            other_copy: machine::can_replace(),
            updates: updates != Updates::Off,
            log: Vec::new(),
            error: None,
            notice: problem,
            closing: false,
        };
        app.set_tweak(Tweak::DlssIndicator, app.dlss_indicator);
        Ok(app)
    }

    fn accept_files(&self, creation: &CreationContext) {
        let Ok(handle) = creation.window_handle() else {
            return;
        };
        if let RawWindowHandle::Win32(window) = handle.as_raw() {
            let sender = self.sender.clone();
            let ctx = creation.egui_ctx.clone();
            let receive = move |files| {
                let _ = sender.send(Message::Dropped(files));
                ctx.request_repaint();
            };
            // The window stays open until the program ends.
            unsafe { drop::accept(window.hwnd.get() as _, receive) };
        }
    }

    fn use_dropped(&mut self, files: &[PathBuf]) {
        if self.page != Page::Driver {
            return;
        }
        self.notice = None;
        match files {
            [file]
                if file
                    .extension()
                    .is_some_and(|kind| kind.eq_ignore_ascii_case("exe")) =>
            {
                self.error = None;
                self.origin = Origin::File;
                self.file = file.display().to_string();
            }
            _ => self.error = Some("Drop only one NVIDIA .exe installer.".into()),
        }
    }

    fn run_in_background(
        &self,
        ctx: &Context,
        work: impl FnOnce(&Sender<Message>) + Send + 'static,
    ) {
        let sender = self.sender.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            work(&sender);
            ctx.request_repaint();
        });
    }

    fn load_drivers(&self, ctx: &Context) {
        // The tests give their own drivers, without a connection.
        if cfg!(test) && !self.gpus.is_empty() {
            return;
        }
        let gpu = self.gpus.first().map(|gpu| gpu.name.clone());
        let studio = self.studio;
        let card = self.card.clone();
        self.run_in_background(ctx, move |sender| {
            let find = || {
                let catalog = Catalog::new();
                let product = match &card {
                    Some(card) => card.id.clone(),
                    None => catalog.product_id(
                        &gpu.context("no NVIDIA card was found")?,
                        Some(gpu::is_portable()),
                    )?,
                };
                catalog.drivers(&product, gpu::is_windows_11(), studio, MAX_DRIVERS)
            };
            let result = find();
            let _ = sender.send(Message::Drivers {
                studio,
                card,
                result,
            });
        });
    }

    fn load_products(&mut self, ctx: &Context) {
        self.products = Some(Vec::new());
        self.run_in_background(ctx, |sender| {
            let _ = sender.send(Message::Products(Catalog::new().products()));
        });
    }

    /// Without an answer, for example without a connection, there is nothing to say.
    fn look_for_new_program(&self, ctx: &Context) {
        self.run_in_background(ctx, |sender| {
            if let Ok(version) = Catalog::new().program_version()
                && machine::is_newer(&version, env!("CARGO_PKG_VERSION"))
            {
                let _ = sender.send(Message::NewProgram(version));
            }
        });
    }

    /// The recommended components depend on whether the card is from a laptop.
    fn choose_card(&mut self, ctx: &Context, card: Option<Product>) {
        let laptop = match &card {
            Some(card) => card.is_laptop(),
            None => self.gpus.iter().any(Gpu::is_laptop),
        };
        if laptop != self.rules.laptop {
            let rules = Arc::make_mut(&mut self.rules);
            rules.laptop = laptop;
            if let Ok(selection) = rules.select(Profile::Recommended, &[], &[]) {
                self.kept = selection.ids().collect();
            }
        }
        self.card = card;
        self.drivers = None;
        self.load_drivers(ctx);
    }

    fn receive(&mut self, ctx: &Context) {
        while let Ok(message) = self.receiver.try_recv() {
            match message {
                Message::Drivers {
                    studio,
                    card,
                    result,
                } if studio == self.studio && card == self.card => {
                    self.version = 0;
                    self.drivers = Some(result.map_err(|error| format!("{error:#}")));
                }
                Message::Drivers { .. } => {}
                Message::Products(Ok(products)) => self.products = Some(products),
                Message::Products(Err(error)) => {
                    self.products = None;
                    self.show_all = false;
                    self.error = Some(format!("{error:#}"));
                }
                Message::NewProgram(version) => self.new_program = Some(version),
                Message::Prepared(result) => {
                    match result {
                        Ok(Preparation::Unknown(folders)) => {
                            self.unknown = folders.into_iter().map(|name| (name, true)).collect();
                            self.notice = Some(UNKNOWN_FOUND.into());
                            self.page = Page::Components;
                        }
                        Ok(Preparation::Ready(prepared)) => {
                            self.prepared = Some(Arc::new(prepared));
                            self.page = Page::Tweaks;
                        }
                        Err(error) => {
                            self.page = Page::Components;
                            if !self.progress.is_cancelled() {
                                self.error = Some(format!("{error:#}"));
                            }
                        }
                    }
                    if self.closing {
                        ctx.send_viewport_cmd(ViewportCommand::Close);
                    }
                }
                Message::Saved(result) => {
                    self.page = Page::Ready;
                    match result {
                        Ok(notice) => self.notice = Some(notice),
                        Err(_) if self.progress.is_cancelled() => {}
                        Err(error) => self.error = Some(format!("{error:#}")),
                    }
                    if self.closing {
                        ctx.send_viewport_cmd(ViewportCommand::Close);
                    }
                }
                Message::Dropped(files) => self.use_dropped(&files),
                Message::Log(line) => self.log.push(line),
                Message::Installed(result) => {
                    self.error = result.err().map(|error| format!("{error:#}"));
                    self.can_undo = tweaks::can_undo(&Root::machine());
                    self.can_distrust = resign::has_trusted(&Root::machine());
                    self.dlss_indicator = tweaks::shows_dlss_indicator(&Root::machine());
                    self.restart_pending = install::restart_pending();
                    self.page = Page::Finished;
                }
            }
        }
    }

    /// Closing halfway would leave temporary files or skip steps of the installation.
    fn guard_close(&mut self, ctx: &Context) {
        if !ctx.input(|input| input.viewport().close_requested()) {
            return;
        }
        match self.page {
            Page::Preparing | Page::Saving => {
                self.closing = true;
                self.progress.cancel();
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            }
            Page::Installing => ctx.send_viewport_cmd(ViewportCommand::CancelClose),
            _ => {}
        }
    }

    fn tick(&mut self, ctx: &Context) {
        self.receive(ctx);
        self.guard_close(ctx);
    }

    fn show(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        header(ui, self.title());
        Panel::bottom("footer")
            .exact_size(60.0)
            .show_separator_line(false)
            .frame(
                Frame::new()
                    .fill(FOOTER)
                    .inner_margin(Margin::symmetric(8, 0)),
            )
            .show(ui, |ui| self.footer(ui, &ctx));
        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(Color32::WHITE)
                    .inner_margin(Margin::same(8)),
            )
            .show(ui, |ui| {
                if let Some(error) = &self.error {
                    announce(&ui.colored_label(RED, error), Live::Assertive);
                    ui.add_space(6.0);
                }
                if let Some(notice) = &self.notice {
                    announce(&ui.label(notice), Live::Polite);
                    ui.add_space(6.0);
                }
                match self.page {
                    Page::Driver => scroll(ui, |ui| self.driver_page(ui, &ctx)),
                    Page::Components => self.components_page(ui),
                    Page::Preparing | Page::Saving => {
                        scroll(ui, |ui| self.preparing_page(ui, &ctx));
                    }
                    Page::Tweaks => self.tweaks_page(ui),
                    Page::Ready => scroll(ui, |ui| self.ready_page(ui, &ctx)),
                    Page::Installing | Page::Finished => scroll(ui, |ui| self.result_page(ui)),
                }
            });
    }

    fn title(&self) -> &'static str {
        match self.page {
            Page::Driver => "Select Driver Version",
            Page::Components => "Select Components",
            Page::Preparing => "Preparing Files",
            Page::Tweaks => "Installation Tweaks",
            Page::Ready => "Ready to Install",
            Page::Saving => "Saving Files",
            Page::Installing => "Installing",
            Page::Finished if self.error.is_some() => "Installation Not Completed",
            Page::Finished => "Installation Finished",
        }
    }

    fn footer(&mut self, ui: &mut Ui, ctx: &Context) {
        let area = ui.max_rect().expand2(vec2(8.0, 0.0));
        ui.painter()
            .hline(area.x_range(), area.top(), Stroke::new(1.0, LINE));
        ui.painter().text(
            area.center(),
            Align2::CENTER_CENTER,
            "Trademarks belong to\ntheir respective owners",
            FontId::proportional(11.0),
            GRAY,
        );
        let back = match self.page {
            Page::Components => Some(Page::Driver),
            Page::Tweaks => Some(Page::Components),
            Page::Ready => Some(Page::Tweaks),
            Page::Finished if self.error.is_some() => Some(Page::Ready),
            _ => None,
        };
        let next = match self.page {
            Page::Driver if self.origin == Origin::Program => Some("Install"),
            Page::Driver | Page::Components | Page::Tweaks => Some("Next"),
            Page::Ready => Some("Install"),
            Page::Finished => Some("Close"),
            Page::Preparing | Page::Saving | Page::Installing => None,
        };
        ui.horizontal_centered(|ui| {
            if let Some(page) = back
                && big_button(ui, "Back", false, true)
            {
                self.error = None;
                self.notice = None;
                self.page = page;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some(text) = next
                    && big_button(ui, text, true, self.can_continue())
                {
                    self.advance(ctx);
                }
            });
        });
    }

    fn can_continue(&self) -> bool {
        match self.page {
            Page::Driver => match self.origin {
                Origin::Program => true,
                Origin::File => !self.file.trim().is_empty(),
                _ => self.chosen_driver().is_some(),
            },
            Page::Tweaks => self.hardware_problem().is_none() && self.choices.check().is_ok(),
            _ => true,
        }
    }

    fn advance(&mut self, ctx: &Context) {
        self.error = None;
        self.notice = None;
        match self.page {
            Page::Driver if self.origin == Origin::Program => {
                self.origin = Origin::Best;
                self.report(
                    machine::install(),
                    "JustTheDriver is installed. Open it from the Start menu.",
                );
            }
            Page::Driver => {
                self.unknown.clear();
                self.page = Page::Components;
            }
            Page::Components => self.prepare(ctx),
            Page::Tweaks => {
                let Some(prepared) = &self.prepared else {
                    return;
                };
                if let Err(error) = prepared.save(&self.choices) {
                    self.error = Some(format!("{error:#}"));
                    return;
                }
                if let Err(error) = self.choices.save(&self.folder) {
                    self.notice = Some(format!(
                        "These settings will not be offered next time: {error:#}"
                    ));
                }
                self.restart_pending = install::restart_pending();
                self.page = Page::Ready;
            }
            Page::Ready => self.install(ctx),
            Page::Finished => ctx.send_viewport_cmd(ViewportCommand::Close),
            Page::Preparing | Page::Saving | Page::Installing => {}
        }
    }

    fn chosen_driver(&self) -> Option<&Driver> {
        let drivers = self.drivers.as_ref()?.as_ref().ok()?;
        match self.origin {
            Origin::Manual => drivers.get(self.version),
            _ => drivers.first(),
        }
    }

    fn prepare(&mut self, ctx: &Context) {
        let source = match self.origin {
            Origin::File => Source::File(PathBuf::from(self.file.trim().trim_matches('"'))),
            _ => match self.chosen_driver() {
                Some(driver) => Source::Online(driver.clone()),
                None => return,
            },
        };
        self.prepared = None;
        self.progress = Arc::default();
        self.speed = Speed::new();
        self.page = Page::Preparing;
        let folder = self.folder.join(DRIVERS_FOLDER);
        let rules = self.rules.clone();
        let kept: Vec<String> = self.kept.iter().cloned().collect();
        let unknown = self.unknown.clone();
        let progress = self.progress.clone();
        self.run_in_background(ctx, move |sender| {
            let result =
                finish(|| prepare_package(source, &folder, &rules, &kept, &unknown, &progress));
            let _ = sender.send(Message::Prepared(result));
        });
    }

    fn save(
        &mut self,
        ctx: &Context,
        work: impl FnOnce(&Prepared, &Progress) -> Result<String> + Send + 'static,
    ) {
        let Some(prepared) = self.prepared.clone() else {
            return;
        };
        self.error = None;
        self.notice = None;
        self.progress = Arc::default();
        self.speed = Speed::new();
        self.page = Page::Saving;
        let progress = self.progress.clone();
        self.run_in_background(ctx, move |sender| {
            let result = finish(|| work(&prepared, &progress));
            let _ = sender.send(Message::Saved(result));
        });
    }

    /// The copy keeps the name of the folder, inside the chosen place.
    fn copy_folder(&mut self, ctx: &Context, place: PathBuf) {
        self.save(ctx, move |prepared, progress| {
            let name = prepared.directory.file_name().context("invalid folder")?;
            let target = place.join(name);
            storage::copy_folder(&prepared.directory, &target, progress)?;
            Ok(format!("The folder was copied to {}", target.display()))
        });
    }

    fn install(&mut self, ctx: &Context) {
        let Some(prepared) = &self.prepared else {
            return;
        };
        self.log.clear();
        self.page = Page::Installing;
        let prepared = prepared.clone();
        let choices = self.choices.clone();
        let repaint = ctx.clone();
        self.run_in_background(ctx, move |sender| {
            let report = |line: String| {
                let _ = sender.send(Message::Log(line));
                repaint.request_repaint();
            };
            let result = finish(|| install::install(&prepared, &choices, &report));
            let _ = sender.send(Message::Installed(result.map(|_| ())));
        });
    }

    fn driver_page(&mut self, ui: &mut Ui, ctx: &Context) {
        ui.add_space(10.0);
        Frame::new()
            .inner_margin(Margin::symmetric(12, 0))
            .show(ui, |ui| {
                match self.gpus.first() {
                    Some(gpu) => {
                        ui.horizontal(|ui| {
                            fact(
                                ui,
                                "Graphics card:",
                                &format!("{} ({})", gpu.name, gpu.device_id),
                            );
                        });
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            let version = gpu.driver_version.as_deref().unwrap_or("none");
                            fact(ui, "Current driver:", version);
                            ui.add_space(14.0);
                            fact(ui, "Laptop:", yes_or_no(gpu.is_laptop()));
                            if let Some(studio) = self.studio_driver {
                                ui.add_space(14.0);
                                fact(ui, "Studio:", yes_or_no(studio));
                            }
                        });
                    }
                    None => {
                        ui.colored_label(RED, "No NVIDIA card was found.");
                    }
                }
                ui.add_space(26.0);
                self.best_driver(ui, ctx);
                ui.add_space(20.0);
                self.manual_driver(ui);
                self.other_card(ui, ctx);
                ui.add_space(20.0);
                self.driver_file(ui);
                ui.add_space(26.0);
                let studio = ui.checkbox(
                    &mut self.studio,
                    "Look for Studio drivers instead of Game Ready",
                );
                if studio.changed() {
                    self.drivers = None;
                    self.load_drivers(ctx);
                    if self.updates {
                        self.report(machine::enable_updates(self.studio), DAILY_CHECK);
                    }
                }
                self.program_options(ui);
            });
    }

    fn best_driver(&mut self, ui: &mut Ui, ctx: &Context) {
        ui.horizontal(|ui| {
            ui.radio_value(
                &mut self.origin,
                Origin::Best,
                "Install best driver for my hardware",
            );
            match &self.drivers {
                None => {
                    ui.spinner();
                }
                Some(Ok(_)) if self.card.is_some() => {}
                Some(Ok(drivers)) => {
                    let Some(driver) = drivers.first() else {
                        return;
                    };
                    let installed = self
                        .gpus
                        .first()
                        .and_then(|gpu| gpu.driver_version.as_ref());
                    let note = if installed == Some(&driver.version) {
                        format!("{} (already installed)", driver.version)
                    } else {
                        driver.version.clone()
                    };
                    ui.colored_label(GRAY, note).on_hover_text(driver.package());
                }
                Some(Err(_)) => {}
            }
        });
        if let Some(Err(error)) = &self.drivers {
            ui.colored_label(RED, error);
            if link(ui, "Refresh") {
                self.drivers = None;
                self.load_drivers(ctx);
            }
        }
    }

    fn manual_driver(&mut self, ui: &mut Ui) {
        let drivers: &[Driver] = match &self.drivers {
            Some(Ok(drivers)) => drivers,
            _ => &[],
        };
        let name = ui.horizontal(|ui| {
            let name = ui.radio_value(
                &mut self.origin,
                Origin::Manual,
                "Manually select a driver version",
            );
            ui.add_space(70.0);
            ui.add_enabled(
                self.origin == Origin::Manual,
                egui::Checkbox::new(&mut self.show_all, "Show all versions"),
            );
            name.id
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.add_space(16.0);
            let describe =
                |driver: &Driver| format!("{}  ({})", driver.version, driver.release_date_time);
            ui.add_enabled_ui(self.origin == Origin::Manual && !drivers.is_empty(), |ui| {
                let shown = if self.show_all {
                    drivers.len()
                } else {
                    RECENT_DRIVERS
                };
                let selected = drivers.get(self.version).map(describe).unwrap_or_default();
                ComboBox::from_id_salt("versions")
                    .width(370.0)
                    .selected_text(selected)
                    .show_ui(ui, |ui| {
                        for (index, driver) in drivers.iter().enumerate().take(shown) {
                            ui.selectable_value(&mut self.version, index, describe(driver));
                        }
                    })
                    .response
                    .labelled_by(name.inner);
            });
            let page = drivers
                .get(if self.origin == Origin::Manual {
                    self.version
                } else {
                    0
                })
                .map(|driver| driver.details_url.as_str())
                .filter(|url| url.starts_with("https://www.nvidia.com/"));
            if let Some(page) = page
                && link(ui, "Release notes")
            {
                open_in_explorer(page);
            }
        });
    }

    fn other_card(&mut self, ui: &mut Ui, ctx: &Context) {
        if self.origin != Origin::Manual || !self.show_all {
            if self.card.is_some() {
                self.choose_card(ctx, None);
            }
            return;
        }
        let Some(products) = &self.products else {
            return self.load_products(ctx);
        };
        let mut chosen = None;
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.add_space(16.0);
            let label = ui.label("For the card:");
            let detected = self
                .gpus
                .first()
                .map_or("Choose one", |gpu| gpu.name.as_str());
            let selected = self.card.as_ref().map_or(detected, |card| &card.name);
            let rows = card_rows(products);
            let list = SearchList {
                id: "products",
                width: 285.0,
                hint: "Type to search by name",
                active: products
                    .iter()
                    .position(|product| Some(product) == self.card.as_ref()),
            };
            let (response, index) = list.show(ui, selected, &rows, &mut self.product_filter);
            response.labelled_by(label.id);
            chosen = index.map(|index| products[index].clone());
        });
        explain(
            ui,
            "Packages for other cards may not support yours. \
             The program warns you before you install.",
        );
        if chosen.is_some() {
            self.choose_card(ctx, chosen);
        }
    }

    fn driver_file(&mut self, ui: &mut Ui) {
        let name = ui.radio_value(&mut self.origin, Origin::File, "Use driver files on disk");
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.add_space(16.0);
            let active = self.origin == Origin::File;
            let input = TextEdit::singleline(&mut self.file)
                .hint_text("NVIDIA .exe installer")
                .desired_width(390.0);
            ui.add_enabled(active, input).labelled_by(name.id);
            if small_button(ui, "Browse…", active)
                && let Some(path) = rfd::FileDialog::new()
                    .add_filter("NVIDIA installer", &["exe"])
                    .pick_file()
            {
                self.file = path.display().to_string();
            }
        });
    }

    fn program_options(&mut self, ui: &mut Ui) {
        if let Some(version) = &self.new_program {
            ui.add_space(14.0);
            if link(ui, &format!("JustTheDriver {version} is available")) {
                open_in_explorer(&format!("https://github.com/{REPOSITORY}/releases/latest"));
            }
        }
        if !self.installed || self.other_copy {
            ui.add_space(14.0);
            let text = if self.installed {
                "Replace the installed JustTheDriver with this one"
            } else {
                "Install JustTheDriver on this machine"
            };
            ui.radio_value(&mut self.origin, Origin::Program, text);
        } else if self.origin == Origin::Program {
            self.origin = Origin::Best;
        }
        ui.add_space(14.0);
        let text = if self.installed {
            "Notify me about new drivers"
        } else {
            "Notify me about new drivers (installs JustTheDriver)"
        };
        if ui.checkbox(&mut self.updates, text).changed() {
            if self.updates {
                self.report(machine::enable_updates(self.studio), DAILY_CHECK);
            } else {
                self.report(
                    machine::disable_updates(),
                    "New drivers are no longer checked.",
                );
            }
            self.updates = Updates::read(&Root::machine()) != Updates::Off;
        }
        let root = Root::machine();
        ui.add_space(14.0);
        ui.horizontal(|ui| {
            if self.can_undo && small_button(ui, "Undo applied tweaks", true) {
                self.report(tweaks::undo(&root), "Tweaks undone. Restart the computer.");
                self.can_undo = tweaks::can_undo(&root);
                self.update_indicator(tweaks::shows_dlss_indicator(&root));
            }
            if self.can_distrust && small_button(ui, "Remove certificates", true) {
                self.report(
                    resign::distrust(&root),
                    "Certificates removed. If Windows rejects the driver, install an unmodified one.",
                );
                self.can_distrust = resign::has_trusted(&root);
            }
        });
    }

    fn report(&mut self, result: Result<()>, success: &str) {
        self.error = None;
        self.notice = None;
        match result {
            Ok(()) => self.notice = Some(success.into()),
            Err(error) => self.error = Some(format!("{error:#}")),
        }
        self.installed = machine::is_installed();
        self.other_copy = machine::can_replace();
    }

    /// A card of this computer, if the prepared driver does not know any of them.
    fn unsupported_card(&self, prepared: &Prepared) -> Option<&Gpu> {
        let added = self.choices.driver.hardware.as_ref();
        let is_supported = |gpu: &Gpu| {
            let is_same = |id: &str| id.eq_ignore_ascii_case(&gpu.device_id);
            prepared
                .models
                .iter()
                .any(|model| is_same(&model.device_id))
                || added.is_some_and(|hardware| is_same(&hardware.device_id))
        };
        let first = self.gpus.first()?;
        (!self.gpus.iter().any(is_supported)).then_some(first)
    }

    /// Why the card to add cannot be used yet, if there is a reason.
    fn hardware_problem(&self) -> Option<String> {
        let hardware = self.choices.driver.hardware.as_ref()?;
        let models = &self.prepared.as_ref()?.models;
        let problem = inf::template(models, hardware).err()?;
        Some(problem.to_string())
    }

    fn set_tweak(&mut self, tweak: Tweak, active: bool) {
        let tweaks = &mut self.choices.tweaks;
        let mut set = |tweak, active| {
            if active {
                tweaks.insert(tweak);
            } else {
                tweaks.remove(&tweak);
            }
        };
        set(tweak, active);
        match tweak {
            Tweak::DlssIndicator => set(Tweak::DlssIndicatorOff, !active && self.dlss_indicator),
            Tweak::MessageInterrupts => {
                self.choices.interrupts = Interrupts {
                    priority: active.then_some(InterruptPriority::Default),
                    policy: active.then_some(InterruptPolicy::Default),
                    processors: 0,
                };
            }
            _ => {}
        }
    }

    /// The option starts as the computer is, so installing keeps it.
    fn update_indicator(&mut self, active: bool) {
        self.dlss_indicator = active;
        self.set_tweak(Tweak::DlssIndicator, active);
    }

    fn use_previous(&mut self, previous: Choices) {
        self.choices = Choices {
            // It is chosen in another page.
            control_panel: self.choices.control_panel,
            ..previous
        };
        let indicator = self.choices.tweaks.contains(&Tweak::DlssIndicator);
        self.set_tweak(Tweak::DlssIndicator, indicator);
        let Choices {
            driver,
            tweaks,
            interrupts,
            programs,
            ..
        } = &self.choices;
        self.expert = driver.without_telemetry
            || programs.is_some()
            || !interrupts.is_empty()
            || EXPERT_TWEAKS.iter().any(|row| tweaks.contains(&row.tweak));
    }

    fn hardware_options(&mut self, ui: &mut Ui) {
        let Some(prepared) = self.prepared.clone() else {
            return;
        };
        let installed = self.gpus.first().map(|gpu| gpu.device_id.as_str());
        let mut active = self.choices.driver.hardware.is_some();
        if ui.checkbox(&mut active, "Add hardware support").changed() {
            self.choices.driver.hardware = active.then(|| Hardware {
                device_id: installed
                    .filter(|id| {
                        let listed = |m: &Model| m.subsystem.is_empty() && m.device_id == *id;
                        !prepared.models.iter().any(listed)
                    })
                    .unwrap_or_default()
                    .into(),
                like: String::new(),
                inf: String::new(),
                name: inf::DEFAULT_NAME.into(),
            });
        }
        explain(ui, "For cards that NVIDIA does not include in this driver.");
        if let Some(hardware) = &mut self.choices.driver.hardware {
            ui.horizontal(|ui| {
                ui.add_space(20.0);
                Grid::new("hardware").num_columns(2).show(ui, |ui| {
                    let template = ui.label("Template:");
                    template_list(ui, &prepared.models, hardware, &mut self.template_filter)
                        .labelled_by(template.id);
                    ui.end_row();

                    let id = ui.label("Id:");
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(inf::NVIDIA_PCI).color(GRAY));
                        ui.add(TextEdit::singleline(&mut hardware.device_id).desired_width(52.0))
                            .labelled_by(id.id);
                        if let Some(installed) = installed {
                            ui.label(
                                RichText::new(format!("Installed: DEV_{installed}")).color(GRAY),
                            );
                        }
                    });
                    ui.end_row();

                    let name = ui.label("Name:");
                    ui.add(TextEdit::singleline(&mut hardware.name).desired_width(270.0))
                        .labelled_by(name.id);
                    ui.end_row();
                });
            });
        }
        if let Some(problem) = self.hardware_problem() {
            ui.horizontal(|ui| {
                ui.add_space(20.0);
                ui.colored_label(RED, problem);
            });
        }
    }

    /// Only visible when a selected option changes the driver, which makes signing it necessary.
    fn signature_options(&mut self, ui: &mut Ui) {
        if !self.choices.driver.modifies() {
            return;
        }
        ui.add_enabled(
            false,
            Checkbox::new(
                &mut true,
                "Rebuild digital signature (required by the selected options)",
            ),
        );
        ui.horizontal(|ui| {
            ui.add_space(20.0);
            ui.vertical(|ui| {
                ui.checkbox(
                    &mut self.choices.driver.keep_signatures,
                    "Use method compatible with Easy Anti-Cheat",
                );
                explain(
                    ui,
                    "Keeps the original signature of the driver programs. Windows warns that it \
                     cannot verify the publisher and waits for your answer, also in an \
                     unattended installation.",
                );
                ui.colored_label(RED, SIGNATURE_WARNING);
            });
        });
    }

    fn components_page(&mut self, ui: &mut Ui) {
        ui.horizontal_top(|ui| {
            let height = ui.available_height();
            Frame::new()
                .stroke(Stroke::new(1.0, Color32::from_gray(170)))
                .inner_margin(Margin::same(10))
                .show(ui, |ui| {
                    ui.set_width(248.0);
                    ui.set_height(height - 24.0);
                    ScrollArea::vertical()
                        .auto_shrink(false)
                        .show(ui, |ui| ui.vertical(|ui| self.component_list(ui)));
                });
            ui.vertical(|ui| {
                ui.set_width(ui.available_width());
                ui.label(self.component_info());
                ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                    ui.horizontal(|ui| {
                        for (text, profile) in [
                            ("All", Profile::All),
                            ("Recommended", Profile::Recommended),
                            ("Minimum", Profile::Minimum),
                        ] {
                            if link(ui, text)
                                && let Ok(selection) = self.rules.select(profile, &[], &[])
                            {
                                self.kept = selection.ids().collect();
                                let all = matches!(profile, Profile::All);
                                self.choices.control_panel = all && !self.safe_mode;
                                if all {
                                    self.unknown.values_mut().for_each(|kept| *kept = true);
                                }
                            }
                        }
                    });
                    if self.safe_mode {
                        ui.add_space(6.0);
                        ui.colored_label(RED, install::SAFE_MODE);
                        if self.kept.contains("nvidia-app") {
                            ui.colored_label(RED, install::SAFE_MODE_APP);
                        }
                    }
                });
            });
        });
    }

    fn component_list(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.y = 4.5;
        let rules = self.rules.clone();
        let mut group = "";
        for (index, component) in rules.components.iter().enumerate() {
            if component.group != group {
                group = &component.group;
                separator(ui, "NVIDIA App components");
            }
            let mut kept = self.kept.contains(&component.id);
            let required = component.default == Policy::Required;
            let row = ui.add_enabled(!required, egui::Checkbox::new(&mut kept, &component.name));
            if row.changed()
                && let Err(error) = rules.toggle(&mut self.kept, &component.id)
            {
                self.error = Some(format!("{error:#}"));
            }
            describe(&row, &rules.explain(component));
            if row.hovered() || row.has_focus() || row.contains_pointer() {
                self.described = Some(component.id.clone());
            }
            if index == 0 {
                let row = ui.add_enabled(
                    !self.safe_mode,
                    Checkbox::new(&mut self.choices.control_panel, "Classic Control Panel"),
                );
                describe(&row, CONTROL_PANEL_INFO);
                if row.hovered() || row.has_focus() {
                    self.described = Some(CONTROL_PANEL.into());
                }
            }
        }
        if !self.unknown.is_empty() {
            separator(ui, "Unknown components");
        }
        for (folder, kept) in &mut self.unknown {
            let row = ui.checkbox(kept, folder);
            describe(&row, UNKNOWN_INFO);
            if row.hovered() || row.has_focus() {
                self.described = Some(format!("{UNKNOWN_FOLDER}{folder}"));
            }
        }
    }

    fn component_info(&self) -> String {
        match self.described.as_deref() {
            None => {
                "Move the pointer over a component, or reach it with the Tab key, to see what it does \
                 and whether you need it."
                    .into()
            }
            Some(CONTROL_PANEL) => CONTROL_PANEL_INFO.into(),
            Some(id) if id.starts_with(UNKNOWN_FOLDER) => UNKNOWN_INFO.into(),
            Some(id) => self
                .rules
                .components
                .iter()
                .find(|component| component.id == id)
                .map(|component| self.rules.explain(component))
                .unwrap_or_default(),
        }
    }

    fn preparing_page(&mut self, ui: &mut Ui, ctx: &Context) {
        let state = self.progress.snapshot();
        let speed = self.speed.update(state.done);
        ctx.request_repaint_after(Duration::from_millis(100));
        ui.add_space(26.0);
        Frame::new()
            .inner_margin(Margin::symmetric(32, 0))
            .show(ui, |ui| {
                let name = state.phase.clone();
                let phase = if speed > 0 && state.total > 0 {
                    format!("{}: {} MB/s", state.phase, speed / 1_000_000)
                } else {
                    state.phase
                };
                ui.label(phase);
                let fraction = state.done as f32 / state.total.max(1) as f32;
                progress_bar(ui, &name, fraction.clamp(0.0, 1.0));
                let detail = self
                    .rules
                    .component_of(&state.detail)
                    .map_or(state.detail.as_str(), |component| {
                        component.name.trim_end_matches(" (required)")
                    });
                ui.horizontal(|ui| {
                    ui.colored_label(GRAY, detail);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let cancelled = self.progress.is_cancelled();
                        let text = if cancelled { "Cancelling…" } else { "Cancel" };
                        if big_button(ui, text, false, !cancelled) {
                            self.progress.cancel();
                        }
                    });
                });
            });
    }

    fn tweaks_page(&mut self, ui: &mut Ui) {
        let height = ui.available_height() - if self.previous.is_some() { 36.0 } else { 0.0 };
        ScrollArea::vertical()
            .auto_shrink(false)
            .max_height(height)
            .show(ui, |ui| self.tweak_list(ui));
        if let Some(previous) = &self.previous {
            ui.add_space(6.0);
            let previous = previous.clone();
            ui.vertical_centered(|ui| {
                if small_button(ui, "Use previous settings", true) {
                    self.use_previous(previous);
                }
            });
        }
    }

    fn tweak_list(&mut self, ui: &mut Ui) {
        ui.add_space(8.0);
        ui.label("These options customize the driver installation.");
        ui.add_space(6.0);
        let options = &mut self.choices.options;
        ui.checkbox(
            &mut options.quiet,
            "Disable installer telemetry and advertising",
        );
        explain(ui, "");
        ui.horizontal(|ui| {
            ui.checkbox(&mut options.unattended, "Unattended express installation");
            if options.unattended {
                ui.checkbox(&mut options.restart, "Allow automatic restart, if needed");
            }
        });
        explain(
            ui,
            "Asks nothing. By using it you accept the NVIDIA license.",
        );
        ui.checkbox(&mut options.clean, "Perform a clean installation");
        explain(ui, "Deletes your previous NVIDIA settings and profiles.");
        self.hardware_options(ui);
        for row in &TWEAKS {
            self.tweak_row(ui, row);
        }
        if ui
            .checkbox(&mut self.expert, "Show expert tweaks")
            .changed()
            && !self.expert
        {
            // Hidden options must not be applied without the user seeing them.
            for row in &EXPERT_TWEAKS {
                self.set_tweak(row.tweak, false);
            }
            self.choices.driver.without_telemetry = false;
            self.choices.programs = None;
        }
        explain(ui, "");
        if self.expert {
            indented(ui, |ui| self.expert_tweaks(ui));
        }
        self.signature_options(ui);
    }

    fn tweak_row(&mut self, ui: &mut Ui, row: &TweakRow) {
        let mut active = self.choices.tweaks.contains(&row.tweak);
        let changed = ui.horizontal(|ui| {
            let changed = ui.checkbox(&mut active, row.text).changed();
            help(ui, row.text, row.help);
            changed
        });
        if changed.inner {
            self.set_tweak(row.tweak, active);
        }
        explain(ui, row.info);
    }

    fn expert_tweaks(&mut self, ui: &mut Ui) {
        let text = "Disable driver telemetry";
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.choices.driver.without_telemetry, text);
            help(ui, text, TELEMETRY_HELP);
        });
        explain(ui, "Changes the switch that the driver itself has.");
        for row in &EXPERT_TWEAKS {
            self.tweak_row(ui, row);
        }
        if !self.choices.interrupts.is_empty() {
            indented(ui, |ui| self.interrupt_options(ui));
        }
        let mut active = self.choices.programs.is_some();
        let text = "Run programs before and after the installation";
        if ui.checkbox(&mut active, text).changed() {
            self.choices.programs = active.then(Programs::default);
        }
        explain(
            ui,
            "JustTheDriver waits until each one ends. If the first one fails, nothing is installed.",
        );
        if let Some(programs) = &mut self.choices.programs {
            indented(ui, |ui| {
                Grid::new("programs").num_columns(2).show(ui, |ui| {
                    for (text, command) in [
                        ("Before installation:", &mut programs.before),
                        ("After installation:", &mut programs.after),
                    ] {
                        let name = ui.label(text);
                        let input = TextEdit::singleline(command)
                            .hint_text("Full path of a program and its arguments")
                            .desired_width(300.0);
                        ui.add(input).labelled_by(name.id);
                        ui.end_row();
                    }
                });
                if let Some(problem) = programs.check().err() {
                    ui.colored_label(RED, problem.to_string());
                }
            });
            ui.add_space(3.0);
        }
    }

    fn interrupt_options(&mut self, ui: &mut Ui) {
        let interrupts = &mut self.choices.interrupts;
        Grid::new("interrupts").num_columns(2).show(ui, |ui| {
            let name = ui.label("Interrupt policy:");
            ui.horizontal(|ui| {
                choice_list(ui, "policy", &POLICIES, &mut interrupts.policy).labelled_by(name.id);
                if interrupts.policy == Some(InterruptPolicy::SpecifiedProcessors)
                    && link(ui, "Select processors")
                {
                    self.choosing_processors = true;
                }
                help(ui, "interrupt policy", POLICY_HELP);
            });
            ui.end_row();
            let name = ui.label("Interrupt priority:");
            ui.horizontal(|ui| {
                choice_list(ui, "priority", &PRIORITIES, &mut interrupts.priority)
                    .labelled_by(name.id);
                help(ui, "interrupt priority", PRIORITY_HELP);
            });
            ui.end_row();
        });
        if let Err(problem) = interrupts.check() {
            ui.colored_label(RED, problem.to_string());
        }
        ui.add_space(3.0);
        if self.choosing_processors {
            let modal = Modal::new(egui::Id::unique("processors")).show(ui.ctx(), |ui| {
                processor_list(ui, &mut interrupts.processors);
                ui.add_space(8.0);
                small_button(ui, "Close", true)
            });
            if modal.inner || modal.should_close() {
                self.choosing_processors = false;
            }
        }
    }

    fn ready_page(&mut self, ui: &mut Ui, ctx: &Context) {
        ui.add_space(10.0);
        let Some(prepared) = &self.prepared else {
            return;
        };
        ui.colored_label(RED, install::EARLY_VERSION);
        ui.add_space(10.0);
        if self.restart_pending {
            ui.colored_label(RED, install::PENDING_RESTART);
            ui.add_space(10.0);
        }
        if let Some(gpu) = self.unsupported_card(prepared) {
            let text = format!(
                "This driver does not support your card, {} ({}). \"Install\" will stop without changing anything.",
                gpu.name, gpu.device_id
            );
            ui.colored_label(RED, text);
            ui.add_space(10.0);
        }
        ui.label("The package is ready. \"Install\" opens the official NVIDIA installer. The screen may flicker or go black for a few seconds.");
        ui.add_space(10.0);
        if self.choices.driver.modifies() {
            ui.colored_label(RED, SIGNATURE_WARNING);
            ui.add_space(10.0);
        }
        // They may come from "Use previous settings", without having seen each one.
        for line in console::describe(&self.choices) {
            ui.label(format!("• {line}"));
        }
        ui.add_space(16.0);
        ui.colored_label(
            GRAY,
            format!(
                "{} files, {} MB\n{}",
                prepared.files,
                prepared.bytes.div_ceil(1_000_000),
                prepared.directory.display()
            ),
        );
        ui.add_space(8.0);
        let mut place = None;
        let mut installer = None;
        Grid::new("actions")
            .spacing(vec2(12.0, 10.0))
            .show(ui, |ui| {
                let about = |ui: &mut Ui, text: &str| {
                    ui.colored_label(GRAY, text);
                    ui.end_row();
                };
                if small_button(ui, "Open folder", true) {
                    open_in_explorer(&prepared.directory.display().to_string());
                }
                about(ui, "Shows the prepared files");
                if small_button(ui, "Copy folder…", true) {
                    place = rfd::FileDialog::new().pick_folder();
                }
                about(ui, "Keeps these options. Install it with justthedriver-cli");
                if small_button(ui, "Build one .exe…", true) {
                    let name = bundle::file_name(prepared).unwrap_or_default();
                    installer = rfd::FileDialog::new()
                        .add_filter("Installer", &["exe"])
                        .set_file_name(name)
                        .save_file();
                }
                about(
                    ui,
                    "Takes a few minutes. The other computer may need internet",
                );
            });
        ui.add_space(6.0);
        ui.colored_label(GRAY, bundle::PERSONAL_USE);
        if let Some(place) = place {
            self.copy_folder(ctx, place);
        } else if let Some(target) = installer {
            self.save(ctx, move |prepared, progress| {
                bundle::build(prepared, &target, progress)?;
                Ok(format!("The installer is ready: {}", target.display()))
            });
        }
    }

    fn result_page(&self, ui: &mut Ui) {
        ui.add_space(10.0);
        for line in &self.log {
            announce(&ui.label(line), Live::Polite);
            ui.add_space(4.0);
        }
        if self.page == Page::Installing {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Do not close this window or turn off the computer.");
            });
        }
    }
}

/// The window waits for the result and cannot be closed meanwhile, so there is always one.
fn finish<T>(work: impl FnOnce() -> Result<T>) -> Result<T> {
    catch_unwind(AssertUnwindSafe(work)).unwrap_or_else(|_| {
        bail!("JustTheDriver failed because of a mistake of its own. Please report it")
    })
}

fn prepare_package(
    source: Source,
    folder: &Path,
    rules: &Rules,
    kept: &[String],
    unknown: &BTreeMap<String, bool>,
    progress: &Progress,
) -> Result<Preparation> {
    let file = match source {
        Source::Online(driver) => {
            progress.start("Connecting to NVIDIA", 0);
            Catalog::new().download(&driver, folder, progress)?
        }
        Source::File(file) => file,
    };
    progress.start("Checking the NVIDIA signature", 0);
    let package = Package::open_signed(&file)?;
    let folders = rules.unknown(package.folders().into_keys());
    if folders.iter().any(|name| !unknown.contains_key(name)) {
        return Ok(Preparation::Unknown(folders));
    }
    let removed = unknown.iter().filter(|(_, kept)| !**kept);
    let selection = rules
        .select(Profile::Minimum, kept, &[])?
        .without_unknown(removed.map(|(name, _)| name.clone()).collect());
    let name = file.file_stem().context("invalid package name")?;
    let output = folder.join(format!("{}-slim", name.to_string_lossy()));
    ensure!(!progress.is_cancelled(), "cancelled");
    remove_previous(&output)?;
    slim::prepare(&package, &selection, &output, progress).map(Preparation::Ready)
}

/// Another copy of the program may be installing it.
fn remove_previous(output: &Path) -> Result<()> {
    if !output.exists() {
        return Ok(());
    }
    let _turn = install::Turn::take().context(install::BUSY)?;
    fs::remove_dir_all(output).with_context(|| format!("could not replace {}", output.display()))
}

/// Explorer opens it without the administrator rights of this program.
fn open_in_explorer(target: &str) {
    if let Ok(windows) = folders::windows() {
        let _ = Command::new(windows.join("explorer.exe"))
            .arg(target)
            .spawn();
    }
}

fn set_style(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    let windows = folders::windows().unwrap_or_default();
    if let Ok(font) = fs::read(windows.join(r"Fonts\segoeui.ttf")) {
        fonts
            .font_data
            .insert("Segoe UI".into(), Arc::new(FontData::from_owned(font)));
        fonts
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .insert(0, "Segoe UI".into());
    }
    ctx.set_fonts(fonts);
    ctx.set_theme(Theme::Light);
    ctx.all_styles_mut(|style| {
        for (kind, font) in &mut style.text_styles {
            font.size = match kind {
                egui::TextStyle::Heading => 19.0,
                egui::TextStyle::Small => 11.5,
                _ => 13.5,
            };
        }
        style.visuals = egui::Visuals::light();
        style.visuals.override_text_color = Some(Color32::BLACK);
        style.visuals.selection.bg_fill = Color32::from_rgb(204, 228, 247);
        let widgets = &mut style.visuals.widgets;
        for state in [
            &mut widgets.inactive,
            &mut widgets.hovered,
            &mut widgets.active,
            &mut widgets.open,
        ] {
            state.corner_radius = CornerRadius::ZERO;
            state.bg_fill = Color32::WHITE;
            state.bg_stroke = Stroke::new(1.0, Color32::from_gray(110));
            state.expansion = 0.0;
        }
        widgets.hovered.bg_stroke.color = ACCENT;
        widgets.active.bg_stroke.color = ACCENT;
    });
}

fn icon() -> IconData {
    const SIZE: i32 = 32;
    let rgba = (0..SIZE * SIZE)
        .flat_map(|index| {
            let (x, y) = (index % SIZE, index / SIZE);
            let short = (x + 7 - y).abs() <= 2 && (7..=14).contains(&x);
            let long = (x + y - 35).abs() <= 2 && (14..=26).contains(&x);
            let color = if short || long { Color32::WHITE } else { GREEN };
            color.to_array()
        })
        .collect();
    IconData {
        rgba,
        width: SIZE as u32,
        height: SIZE as u32,
    }
}

fn header(ui: &mut Ui, title: &str) {
    Panel::top("header")
        .exact_size(64.0)
        .show_separator_line(false)
        .frame(
            Frame::new()
                .fill(Color32::WHITE)
                .inner_margin(Margin::symmetric(18, 0)),
        )
        .show(ui, |ui| {
            let area = ui.max_rect().expand2(vec2(18.0, 0.0));
            ui.painter()
                .hline(area.x_range(), area.bottom() - 1.0, Stroke::new(1.0, LINE));
            ui.horizontal_centered(|ui| announce(&ui.heading(title), Live::Polite));
        });
}

/// A screen reader says it when it appears or changes.
fn announce(response: &Response, live: Live) {
    response
        .ctx
        .accesskit_node_builder(response.id, |node| node.set_live(live));
}

/// What is shown in another place of the window while this control has the pointer or the focus.
fn describe(response: &Response, text: &str) {
    response
        .ctx
        .accesskit_node_builder(response.id, |node| node.set_description(text));
}

fn fact(ui: &mut Ui, name: &str, value: &str) {
    ui.label(RichText::new(name).strong().color(GRAY));
    ui.label(value);
}

fn yes_or_no(value: bool) -> &'static str {
    if value { "Yes" } else { "No" }
}

fn indented(ui: &mut Ui, content: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.add_space(20.0);
        ui.vertical(content);
    });
}

fn help(ui: &mut Ui, topic: &str, page: &str) {
    if page.is_empty() {
        return;
    }
    let link = link_response(ui, "Help").on_hover_text(page);
    // Several links with the same text would sound the same in a screen reader.
    link.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Link, true, format!("Help about {topic}"))
    });
    if link.clicked() {
        open_in_explorer(page);
    }
}

fn choice_list<T: Copy + PartialEq>(
    ui: &mut Ui,
    id: &str,
    values: &[(T, &str)],
    chosen: &mut Option<T>,
) -> Response {
    let name = values
        .iter()
        .find(|(value, _)| Some(*value) == *chosen)
        .map_or("", |(_, name)| name);
    ComboBox::from_id_salt(id)
        .width(190.0)
        .selected_text(name)
        .show_ui(ui, |ui| {
            for (value, name) in values {
                ui.selectable_value(chosen, Some(*value), *name);
            }
        })
        .response
}

fn processor_list(ui: &mut Ui, processors: &mut u64) {
    let available = tweaks::available_processors();
    ui.label("Select the processors that handle the interrupts of the card.");
    ui.add_space(6.0);
    Grid::new("processors").num_columns(6).show(ui, |ui| {
        for index in 0..64 {
            let bit = 1u64 << index;
            let mut active = *processors & bit != 0;
            let row = Checkbox::new(&mut active, format!("CPU #{index}"));
            // One that is selected but absent can only be cleared.
            if ui
                .add_enabled((available | *processors) & bit != 0, row)
                .changed()
            {
                *processors ^= bit;
            }
            if index % 6 == 5 {
                ui.end_row();
            }
        }
    });
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        let name = ui.label("Hex value:");
        let id = ui.scope_id().with("mask");
        let typed = ui.data(|data| data.get_temp::<String>(id));
        let mut text = typed.unwrap_or_else(|| format!("0x{processors:X}"));
        let field = ui
            .add(TextEdit::singleline(&mut text).id(id).desired_width(150.0))
            .labelled_by(name.id);
        if field.changed() {
            // Without any processor, the page says so and does not continue.
            *processors = parse_mask(&text).unwrap_or(0);
        }
        // While someone types, the text stays as it is. Later it shows the value in use.
        let is_typing = field.has_focus();
        ui.data_mut(|data| {
            if is_typing {
                data.insert_temp(id, text);
            } else {
                data.remove_temp::<String>(id);
            }
        });
    });
}

fn parse_mask(text: &str) -> Option<u64> {
    let text = text.trim().to_ascii_lowercase();
    u64::from_str_radix(text.strip_prefix("0x").unwrap_or(&text), 16).ok()
}

fn describe_model(model: &Model) -> String {
    format!("{} [{}] {}", model.name, model.id(), model.inf)
}

fn template_list(
    ui: &mut Ui,
    models: &[Model],
    hardware: &mut Hardware,
    filter: &mut String,
) -> Response {
    let is_active = |model: &Model| model.inf == hardware.inf && model.id() == hardware.like;
    let rows: Vec<String> = models.iter().map(describe_model).collect();
    let active = models.iter().position(is_active);
    let list = SearchList {
        id: "models",
        width: 400.0,
        hint: "Type to search by name, ID or file",
        active,
    };
    let selected = active.map_or("", |index| &rows[index]);
    let (response, chosen) = list.show(ui, selected, &rows, filter);
    if let Some(model) = chosen.map(|index| &models[index]) {
        hardware.like = model.id();
        hardware.inf.clone_from(&model.inf);
    }
    response
}

/// A long list where you can type to search.
struct SearchList {
    id: &'static str,
    width: f32,
    hint: &'static str,
    active: Option<usize>,
}

/// The series is only shown for repeated names, because all of them would not fit.
fn card_rows(cards: &[Product]) -> Vec<String> {
    let mut times: BTreeMap<&str, u32> = BTreeMap::new();
    for card in cards {
        *times.entry(&card.name).or_default() += 1;
    }
    let row = |card: &Product| {
        let text = format!("{} (ID {})", card.name, card.id);
        if times[card.name.as_str()] > 1 && !card.series.is_empty() {
            format!("{text}, {}", card.series)
        } else {
            text
        }
    };
    cards.iter().map(row).collect()
}

impl SearchList {
    fn show(
        &self,
        ui: &mut Ui,
        selected: &str,
        rows: &[String],
        filter: &mut String,
    ) -> (Response, Option<usize>) {
        let mut chosen = None;
        let response = ComboBox::from_id_salt(self.id)
            .width(self.width)
            .height(280.0)
            .truncate()
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .selected_text(selected)
            .show_ui(ui, |ui| {
                let search = TextEdit::singleline(filter)
                    .hint_text(self.hint)
                    .desired_width(f32::INFINITY);
                ui.add(search).widget_info(|| {
                    egui::WidgetInfo::labeled(egui::Role::TextInput, true, self.hint)
                });
                let words: Vec<String> = filter.split_whitespace().map(str::to_lowercase).collect();
                let found: Vec<(usize, &String)> = rows
                    .iter()
                    .enumerate()
                    .filter(|(_, text)| {
                        let text = text.to_lowercase();
                        words.iter().all(|word| text.contains(word))
                    })
                    .collect();
                ui.style_mut().wrap_mode = Some(TextWrapMode::Extend);
                let height = ui.spacing().interact_size.y;
                ScrollArea::vertical().max_height(220.0).show_rows(
                    ui,
                    height,
                    found.len(),
                    |ui, range| {
                        for (index, text) in &found[range] {
                            let active = self.active == Some(*index);
                            if ui.selectable_label(active, *text).clicked() {
                                chosen = Some(*index);
                                ui.close();
                            }
                        }
                    },
                );
            })
            .response;
        (response, chosen)
    }
}

/// For small screens, where a page does not fit.
fn scroll(ui: &mut Ui, page: impl FnOnce(&mut Ui)) {
    ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        ui.vertical(page);
    });
}

fn explain(ui: &mut Ui, info: &str) {
    if !info.is_empty() {
        ui.horizontal(|ui| {
            ui.add_space(20.0);
            ui.add(egui::Label::new(RichText::new(info).small().color(GRAY)).wrap());
        });
    }
    ui.add_space(3.0);
}

fn separator(ui: &mut Ui, text: &str) {
    let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::hover());
    let painter = ui.painter();
    let label = painter.text(
        area.center(),
        Align2::CENTER_CENTER,
        text,
        FontId::proportional(12.5),
        Color32::BLACK,
    );
    let stroke = Stroke::new(1.0, Color32::from_gray(150));
    painter.hline(area.left()..=label.left() - 6.0, area.center().y, stroke);
    painter.hline(label.right() + 6.0..=area.right(), area.center().y, stroke);
}

fn progress_bar(ui: &mut Ui, name: &str, fraction: f32) {
    let (area, response) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
    response.widget_info(|| {
        let mut info = egui::WidgetInfo::new(egui::Role::ProgressIndicator);
        info.label = Some(name.to_owned());
        info.value = Some(f64::from(fraction));
        info
    });
    response.ctx.accesskit_node_builder(response.id, |node| {
        node.set_min_numeric_value(0.0);
        node.set_max_numeric_value(1.0);
    });
    let painter = ui.painter();
    painter.rect_filled(area, 0.0, Color32::from_gray(230));
    let filled = Rect::from_min_max(
        area.min,
        pos2(area.left() + area.width() * fraction, area.bottom()),
    );
    painter.rect_filled(filled, 0.0, GREEN);
    painter.rect_stroke(
        area,
        0.0,
        Stroke::new(1.0, Color32::from_gray(188)),
        StrokeKind::Inside,
    );
}

fn big_button(ui: &mut Ui, text: &str, primary: bool, enabled: bool) -> bool {
    let border = if primary && enabled { ACCENT } else { GRAY };
    let button = Button::new(text)
        .min_size(vec2(150.0, 40.0))
        .fill(BUTTON)
        .stroke(Stroke::new(1.0, border));
    ui.add_enabled(enabled, button).clicked()
}

fn small_button(ui: &mut Ui, text: &str, enabled: bool) -> bool {
    let button = Button::new(text)
        .min_size(vec2(75.0, 24.0))
        .fill(BUTTON)
        .stroke(Stroke::new(1.0, GRAY));
    ui.add_enabled(enabled, button).clicked()
}

fn link(ui: &mut Ui, text: &str) -> bool {
    link_response(ui, text).clicked()
}

fn link_response(ui: &mut Ui, text: &str) -> Response {
    let text = RichText::new(text)
        .color(Color32::from_rgb(0, 0, 238))
        .underline();
    ui.link(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{
        Harness,
        kittest::{NodeT, Queryable},
    };

    fn driver(version: &str) -> Driver {
        Driver {
            version: version.into(),
            download_url: format!("https://us.download.nvidia.com/{version}.exe"),
            release_date_time: "Tue Dec 01, 2026".into(),
            details_url: "https://www.nvidia.com/en-us/drivers/details/1/".into(),
        }
    }

    fn app(folder: &Path) -> App {
        let gpu = Gpu {
            name: "NVIDIA GeForce RTX 4070 SUPER".into(),
            device_id: "2783".into(),
            driver_version: Some("621.47".into()),
            portable: false,
        };
        let mut app = App::new(folder.to_owned(), vec![gpu]).unwrap();
        app.can_undo = false;
        app.can_distrust = false;
        app.installed = false;
        app.other_copy = false;
        app.updates = false;
        app.studio = false;
        app.studio_driver = Some(false);
        app.safe_mode = false;
        app.dlss_indicator = false;
        app.choices.tweaks.clear();
        app.drivers = Some(Ok(vec![driver("621.47"), driver("621.40")]));
        app
    }

    fn window<'a>(app: App) -> Harness<'a, App> {
        let mut window = Harness::builder()
            .with_size(WINDOW)
            .with_context_setup(|ctx: &Context| {
                crate::only_system_libraries();
                set_style(ctx);
            })
            .wgpu_setup(software_rendering())
            .build_ui_state(
                |ui, app: &mut App| {
                    app.tick(ui.ctx());
                    app.show(ui);
                },
                app,
            );
        window.run_steps(3);
        window
    }

    fn click(window: &mut Harness<App>, text: &str) {
        window.get_by_label(text).click();
        window.run_steps(3);
    }

    #[test]
    fn copies_the_folder_and_returns_to_the_last_page() {
        let folder = tempfile::tempdir().unwrap();
        let source = folder.path().join("driver-slim");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("setup.cfg"), "").unwrap();
        let mut app = app(folder.path());
        app.page = Page::Ready;
        let mut prepared = Prepared::sample("2783");
        prepared.directory = source;
        app.prepared = Some(Arc::new(prepared));
        let mut window = window(app);
        let ctx = window.ctx.clone();
        let place = folder.path().join("other");
        for expected in [true, false] {
            window.state_mut().copy_folder(&ctx, place.clone());
            while window.state().page == Page::Saving {
                window.step();
            }
            assert!(window.state().page == Page::Ready);
            assert_eq!(window.state().notice.is_some(), expected);
            assert_eq!(window.state().error.is_none(), expected);
        }
        assert!(place.join("driver-slim/setup.cfg").is_file());
    }

    #[test]
    fn warns_that_it_can_be_unstable_before_installing() {
        let folder = tempfile::tempdir().unwrap();
        let mut app = app(folder.path());
        app.page = Page::Ready;
        app.prepared = Some(Arc::new(Prepared::sample("2783")));
        let mut window = window(app);
        window.set_size(vec2(WINDOW.x, 424.0));
        window.run_steps(3);
        let warning = window.get_by_label(install::EARLY_VERSION).rect();
        let button = window.get_by_label("Install").rect();
        assert!(warning.bottom() < button.top());
    }

    #[test]
    fn choosing_the_app_marks_what_it_needs() {
        let folder = tempfile::tempdir().unwrap();
        let mut window = window(app(folder.path()));
        click(&mut window, "Next");
        click(&mut window, "NVIDIA App");
        for id in ["container", "telemetry", "shadowplay"] {
            assert!(window.state().kept.contains(id), "{id}");
        }
        click(&mut window, "Minimum");
        assert_eq!(window.state().kept.len(), 1);
        click(&mut window, "Back");
        assert!(window.state().page == Page::Driver);
    }

    fn repeated_cards() -> Vec<Product> {
        [
            ("815", "GeForce GTX 1080", "GeForce 10 Series"),
            ("819", "GeForce GTX 1080", "GeForce 10 Series (Notebooks)"),
            ("1015", "GeForce RTX 4070", "GeForce RTX 40 Series"),
        ]
        .map(|(id, name, series)| Product {
            id: id.into(),
            name: name.into(),
            series: series.into(),
            data_center: false,
        })
        .into()
    }

    #[test]
    fn tells_repeated_cards_apart() {
        assert_eq!(
            card_rows(&repeated_cards()),
            [
                "GeForce GTX 1080 (ID 815), GeForce 10 Series",
                "GeForce GTX 1080 (ID 819), GeForce 10 Series (Notebooks)",
                "GeForce RTX 4070 (ID 1015)",
            ]
        );
    }

    #[test]
    fn another_card_changes_the_list_and_the_components() {
        let folder = tempfile::tempdir().unwrap();
        let mut app = app(folder.path());
        app.origin = Origin::Manual;
        app.show_all = true;
        app.products = Some(vec![
            Product {
                id: "1".into(),
                name: "GeForce GTX 1080".into(),
                series: String::new(),
                data_center: false,
            },
            Product {
                id: "2".into(),
                name: "GeForce RTX 4070 Laptop GPU".into(),
                series: String::new(),
                data_center: false,
            },
        ]);
        let mut window = window(app);
        let recommended = window.state().kept.clone();
        window
            .get_by_role_and_label(egui::Role::ComboBox, "For the card:")
            .click();
        window.run_steps(3);
        click(&mut window, "GeForce RTX 4070 Laptop GPU (ID 2)");
        let app = window.state();
        assert_eq!(app.card.as_ref().unwrap().id, "2");
        assert!(app.drivers.is_none() && app.rules.laptop);
        assert_ne!(app.kept, recommended);
        window.state_mut().drivers = Some(Ok(vec![driver("582.78")]));
        window.step();
        assert!(window.query_by_label("582.78").is_none());

        // The best driver is always the one for the card of this computer.
        window.state_mut().origin = Origin::Best;
        window.step();
        assert!(window.state().card.is_none());
        assert_eq!(window.state().kept, recommended);
    }

    #[test]
    fn warns_about_a_driver_for_another_card() {
        let folder = tempfile::tempdir().unwrap();
        let mut app = app(folder.path());
        assert!(app.unsupported_card(&Prepared::sample("2783")).is_none());
        let other = Prepared::sample("1B80");
        assert!(app.unsupported_card(&other).is_some());
        app.gpus.push(Gpu {
            name: "NVIDIA GeForce GTX 1080".into(),
            device_id: "1B80".into(),
            driver_version: None,
            portable: false,
        });
        assert!(app.unsupported_card(&other).is_none());
        app.gpus.pop();
        app.choices.driver.hardware = Some(Hardware {
            device_id: "2783".into(),
            like: "1B80".into(),
            inf: String::new(),
            name: inf::DEFAULT_NAME.into(),
        });
        assert!(app.unsupported_card(&other).is_none());
    }

    #[test]
    fn a_hidden_window_does_not_close_during_an_installation() {
        let folder = tempfile::tempdir().unwrap();
        for (page, stays) in [
            (Page::Installing, true),
            (Page::Preparing, true),
            (Page::Ready, false),
        ] {
            let mut app = app(folder.path());
            app.page = page;
            let mut input = egui::RawInput::default();
            let window = input.viewports.entry(input.viewport_id).or_default();
            window.events.push(egui::ViewportEvent::Close);
            let output = Context::default().run_logic(&input, |ctx| {
                eframe::App::logic(&mut app, ctx, &mut eframe::Frame::_new_kittest());
            });
            let cancelled = output
                .viewport_commands
                .values()
                .flatten()
                .any(|command| *command == ViewportCommand::CancelClose);
            assert_eq!(cancelled, stays);
            assert_eq!(app.progress.is_cancelled(), page == Page::Preparing);
        }
    }

    #[test]
    fn the_last_page_shows_the_programs_and_tweaks() {
        let folder = tempfile::tempdir().unwrap();
        let mut app = app(folder.path());
        app.page = Page::Ready;
        app.prepared = Some(Arc::new(Prepared::sample("2783")));
        app.use_previous(Choices {
            tweaks: [Tweak::DisableHdcp].into(),
            programs: Some(Programs {
                before: r"C:\tools\clean.exe /all".into(),
                ..Default::default()
            }),
            ..Default::default()
        });
        let window = window(app);
        window.get_by_label(r"• Runs before installing: C:\tools\clean.exe /all");
        window.get_by_label("• Tweak: disable-hdcp");
    }

    #[test]
    fn screen_readers_hear_the_results_and_the_descriptions() {
        let folder = tempfile::tempdir().unwrap();
        let mut app = app(folder.path());
        app.page = Page::Components;
        app.error = Some("it failed".into());
        app.notice = Some("it is ready".into());
        let mut window = window(app);
        for (text, live) in [
            ("it failed", Live::Assertive),
            ("it is ready", Live::Polite),
            ("Select Components", Live::Polite),
        ] {
            assert_eq!(window.get_by_label(text).accesskit_node().live(), live);
        }
        let rules = &window.state().rules;
        for component in &rules.components {
            let row = window.get_by_label(&component.name);
            let description = row.accesskit_node().description();
            assert_eq!(description, Some(rules.explain(component)));
        }
        let app = window.state_mut();
        app.page = Page::Preparing;
        app.progress.start("Copying installer files", 100);
        window.run_steps(2);
        window.get_by_role_and_label(egui::Role::ProgressIndicator, "Copying installer files");
    }

    #[test]
    fn the_small_texts_have_enough_contrast() {
        let light = |color: Color32| {
            let [red, green, blue, _] = egui::Rgba::from(color).to_array();
            0.2126 * red + 0.7152 * green + 0.0722 * blue + 0.05
        };
        for (text, background) in [
            (GRAY, FOOTER),
            (GRAY, Color32::WHITE),
            (RED, Color32::WHITE),
        ] {
            assert!(light(background) / light(text) >= 4.5, "{text:?}");
        }
    }

    #[test]
    fn a_job_that_panics_still_has_a_result() {
        assert_eq!(finish(|| Ok(1)).unwrap(), 1);
        assert!(finish::<()>(|| panic!("expected by the test")).is_err());
    }

    #[test]
    fn says_why_it_cannot_continue_or_use_the_settings() {
        let folder = tempfile::tempdir().unwrap();
        fs::write(folder.path().join(crate::choices::FILE), "{").unwrap();
        let mut app = app(folder.path());
        assert!(app.notice.take().unwrap().contains("previous settings"));
        app.page = Page::Tweaks;
        app.expert = true;
        app.choices.programs = Some(Programs {
            before: format!(
                "\"{}\" \u{202A}x",
                std::env::current_exe().unwrap().display()
            ),
            ..Default::default()
        });
        let window = window(app);
        assert!(!window.state().can_continue());
        window.get_by_label("A command has characters that cannot be shown.");
    }

    #[test]
    fn does_not_replace_a_folder_that_is_being_installed() {
        let folder = tempfile::tempdir().unwrap();
        let output = folder.path().join("driver-slim");
        fs::create_dir(&output).unwrap();
        let turn = install::Turn::take().unwrap();
        assert!(remove_previous(&output).is_err() && output.exists());
        std::mem::drop(turn);
        remove_previous(&output).unwrap();
        assert!(!output.exists());
    }

    /// What Narrator reads and what the Tab key reaches.
    #[test]
    fn every_control_has_a_name_and_the_keyboard_reaches_it() {
        use egui::Role::*;
        let folder = tempfile::tempdir().unwrap();
        for (page, origin) in [
            (Page::Driver, Origin::Manual),
            (Page::Driver, Origin::File),
            (Page::Components, Origin::Best),
            (Page::Tweaks, Origin::Best),
            (Page::Ready, Origin::Best),
        ] {
            let mut app = app(folder.path());
            app.page = page;
            app.expert = true;
            app.origin = origin;
            app.show_all = true;
            app.products = Some(Vec::new());
            app.previous = Some(Choices::default());
            app.prepared = Some(Arc::new(Prepared::sample("2783")));
            app.set_tweak(Tweak::MessageInterrupts, true);
            app.choices.programs = Some(Programs::default());
            app.choices.driver.hardware = Some(Hardware {
                device_id: "ABCD".into(),
                like: "2783".into(),
                inf: "nv_dispi.inf".into(),
                name: inf::DEFAULT_NAME.into(),
            });
            let mut window = window(app);
            let is_control = |role| {
                matches!(
                    role,
                    Button | CheckBox | RadioButton | ComboBox | TextInput | Link
                )
            };
            let mut waiting = BTreeSet::new();
            for node in window.get_all_by(|_| true) {
                let node = node.accesskit_node();
                if is_control(node.role()) && !node.is_disabled() {
                    let name = node.label().unwrap_or_default();
                    assert!(!name.trim().is_empty(), "{:?} without a name", node.role());
                    waiting.insert(name);
                }
            }
            assert!(waiting.len() > 2);
            for _ in 0..80 {
                window.key_press(egui::Key::Tab);
                window.run_steps(2);
                for node in window.query_all_by(|node| node.is_focused()) {
                    waiting.remove(&node.accesskit_node().label().unwrap_or_default());
                }
            }
            assert!(waiting.is_empty(), "the keyboard misses {waiting:?}");
        }
    }

    #[test]
    fn the_search_of_a_list_has_a_name() {
        let rows = ["one".to_owned(), "two".to_owned()];
        let mut filter = String::new();
        let mut window = Harness::new_ui(|ui| {
            let list = SearchList {
                id: "list",
                width: 200.0,
                hint: "Search a card",
                active: None,
            };
            let label = ui.label("Card");
            let (response, _) = list.show(ui, "Choose", &rows, &mut filter);
            response.labelled_by(label.id);
        });
        window.get_by_role(egui::Role::ComboBox).click();
        window.run();
        window.get_by_role_and_label(egui::Role::TextInput, "Search a card");
    }

    #[test]
    fn the_window_opens_above_the_taskbar() {
        let free = |width, height| Rect::from_min_size(pos2(0.0, 0.0), vec2(width, height));
        // 1366x768 at 150 %, 1920x1080 at 150 % and at 100 %, with a taskbar of 48.
        for free in [
            free(911.0, 464.0),
            free(1280.0, 672.0),
            free(1920.0, 1032.0),
        ] {
            let (position, size) = place(free);
            assert!(position.y >= 0.0 && position.y + size.y + 40.0 <= free.bottom());
        }
        assert_eq!(place(free(1920.0, 1032.0)).1, WINDOW);
        assert_eq!(place(free(0.0, 0.0)).1, WINDOW);
    }

    #[test]
    fn every_page_fits_in_a_small_screen() {
        let folder = tempfile::tempdir().unwrap();
        for page in [Page::Driver, Page::Components, Page::Tweaks, Page::Ready] {
            let mut app = app(folder.path());
            app.page = page;
            app.expert = true;
            app.origin = Origin::Manual;
            app.prepared = Some(Arc::new(Prepared::sample("2783")));
            let mut window = window(app);
            // 1366x768 at 150 %, without the taskbar and the title.
            window.set_size(vec2(WINDOW.x, 424.0));
            window.run_steps(3);
            let next = if page == Page::Ready {
                "Install"
            } else {
                "Next"
            };
            assert!(window.get_by_label(next).rect().bottom() <= 424.0);
            let last = match page {
                Page::Driver => "Look for Studio drivers instead of Game Ready",
                Page::Components => "Minimum",
                Page::Tweaks => "Show expert tweaks",
                _ => "Open folder",
            };
            window.get_by_label(last).scroll_to_me();
            window.run_steps(30);
            let bottom = window.get_by_label(last).rect().bottom();
            assert!(bottom <= 424.0 - 60.0, "{last}: {bottom}");
        }
    }

    #[test]
    fn next_waits_for_a_usable_driver() {
        let folder = tempfile::tempdir().unwrap();
        let mut app = app(folder.path());
        app.drivers = Some(Err("no connection".into()));
        let mut window = window(app);
        window.get_by_label("no connection");
        assert!(!window.state().can_continue());
        window.state_mut().origin = Origin::File;
        window.state_mut().file = r"C:\driver.exe".into();
        assert!(window.state().can_continue());
    }

    #[test]
    fn refresh_repeats_a_failed_search() {
        let folder = tempfile::tempdir().unwrap();
        let mut app = app(folder.path());
        assert!(window(app).query_by_label("Refresh").is_none());
        app = self::app(folder.path());
        // Without a card the search fails before it uses the network.
        app.gpus.clear();
        app.drivers = Some(Err("no connection".into()));
        let mut window = window(app);
        click(&mut window, "Refresh");
        assert!(window.query_by_label("no connection").is_none());
        for _ in 0..100 {
            if window.state().drivers.is_some() {
                break;
            }
            thread::sleep(Duration::from_millis(20));
            window.run_steps(1);
        }
        window.get_by_label("no NVIDIA card was found");
        window.state_mut().drivers = Some(Ok(vec![driver("621.47")]));
        window.run_steps(2);
        assert!(window.query_by_label("Refresh").is_none() && window.state().can_continue());
    }

    #[test]
    fn a_dropped_installer_is_selected_and_other_files_are_rejected() {
        let folder = tempfile::tempdir().unwrap();
        let mut window = window(app(folder.path()));
        let mut drop = |files: &[&str]| {
            let files = files.iter().map(PathBuf::from).collect();
            let app = window.state_mut();
            app.sender.send(Message::Dropped(files)).unwrap();
            window.run_steps(2);
            let app = window.state();
            (
                app.origin == Origin::File,
                app.file.clone(),
                app.error.is_some(),
            )
        };
        assert_eq!(drop(&[r"C:\a.txt"]), (false, "".into(), true));
        assert_eq!(drop(&[r"C:\a.exe", r"C:\b.exe"]), (false, "".into(), true));
        assert_eq!(drop(&[r"C:\a b.EXE"]), (true, r"C:\a b.EXE".into(), false));
    }

    #[test]
    fn unknown_components_are_listed_selected_and_can_be_cleared() {
        let folder = tempfile::tempdir().unwrap();
        let mut app = app(folder.path());
        app.page = Page::Preparing;
        let found = Preparation::Unknown(vec!["NewThing".into()]);
        app.sender.send(Message::Prepared(Ok(found))).unwrap();
        let mut window = window(app);
        assert!(window.state().page == Page::Components);
        window.get_by_label(UNKNOWN_FOUND);
        assert!(window.state().unknown["NewThing"]);
        window.get_by_label("NewThing").scroll_to_me();
        window.run_steps(5);
        click(&mut window, "NewThing");
        assert!(!window.state().unknown["NewThing"]);
        window.get_by_label(UNKNOWN_INFO);
    }

    #[test]
    fn clearing_a_dlss_indicator_that_was_on_turns_it_off() {
        let folder = tempfile::tempdir().unwrap();
        let mut app = app(folder.path());
        app.page = Page::Tweaks;
        let mut window = window(app);
        click(&mut window, "Enable DLSS indicator");
        click(&mut window, "Enable DLSS indicator");
        assert!(window.state().choices.tweaks.is_empty());
        let app = window.state_mut();
        app.dlss_indicator = true;
        app.set_tweak(Tweak::DlssIndicator, true);
        window.run_steps(2);
        click(&mut window, "Enable DLSS indicator");
        assert_eq!(
            window.state().choices.tweaks,
            [Tweak::DlssIndicatorOff].into()
        );
        window.state_mut().use_previous(Choices::default());
        assert_eq!(
            window.state().choices.tweaks,
            [Tweak::DlssIndicatorOff].into()
        );
    }

    #[test]
    fn specified_processors_need_a_choice() {
        let folder = tempfile::tempdir().unwrap();
        let mut app = app(folder.path());
        app.page = Page::Tweaks;
        app.expert = true;
        app.set_tweak(Tweak::MessageInterrupts, true);
        app.choices.interrupts.policy = Some(InterruptPolicy::SpecifiedProcessors);
        let mut window = window(app);
        assert!(!window.state().can_continue());
        window.get_by_label("Select processors").scroll_to_me();
        window.run_steps(5);
        click(&mut window, "Select processors");
        click(&mut window, "CPU #0");
        assert_eq!(window.get_by_label("Hex value:").value().unwrap(), "0x1");
        if tweaks::available_processors() != u64::MAX {
            window.get_by_label("CPU #63").click();
            window.run_steps(3);
        }
        assert_eq!(window.state().choices.interrupts.processors, 1);
        let all = format!("{:x}", tweaks::available_processors());
        window.get_by_label("Hex value:").focus();
        window.run_steps(3);
        window.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        window.run_steps(3);
        window.get_by_label("Hex value:").type_text(&all);
        window.run_steps(3);
        assert_eq!(
            window.state().choices.interrupts.processors,
            tweaks::available_processors()
        );
        click(&mut window, "Close");
        assert!(!window.state().choosing_processors && window.state().can_continue());

        click(&mut window, "Select processors");
        window.get_by_label("Hex value:").focus();
        window.run_steps(3);
        window.get_by_label("Hex value:").type_text("z");
        window.run_steps(3);
        assert_eq!(window.state().choices.interrupts.processors, 0);
        assert!(!window.state().can_continue());
    }

    #[test]
    fn a_card_problem_is_not_of_the_programs() {
        let folder = tempfile::tempdir().unwrap();
        let mut app = app(folder.path());
        app.page = Page::Tweaks;
        app.expert = true;
        app.choices.programs = Some(Programs::default());
        app.choices.driver.hardware = Some(Hardware::default());
        let problem = app.choices.check_text().unwrap_err().to_string();
        let window = window(app);
        assert!(window.query_by_label(&problem).is_none());
        assert!(!window.state().can_continue());
    }

    #[test]
    fn reads_processors_in_hexadecimal() {
        for (text, expected) in [("0xF0", Some(0xF0)), (" ff ", Some(0xFF)), ("g", None)] {
            assert_eq!(parse_mask(text), expected);
        }
    }

    #[test]
    fn the_settings_are_kept_without_installing() {
        let folder = tempfile::tempdir().unwrap();
        let directory = folder.path().join("driver-slim");
        fs::create_dir_all(directory.join("NVI2")).unwrap();
        let mut app = app(folder.path());
        app.page = Page::Tweaks;
        let mut prepared = Prepared::sample("2783");
        prepared.directory = directory;
        app.prepared = Some(Arc::new(prepared));
        app.choices.options.clean = true;
        let mut window = window(app);
        click(&mut window, "Next");
        assert_eq!(window.state().error, None);
        assert!(window.state().page == Page::Ready);
        assert!(Choices::load(folder.path()).unwrap().unwrap().options.clean);
    }

    #[test]
    fn an_option_that_is_no_longer_there_is_not_selected() {
        let folder = tempfile::tempdir().unwrap();
        for (installed, expected) in [(false, Origin::Program), (true, Origin::Best)] {
            let mut app = app(folder.path());
            app.origin = Origin::Program;
            app.installed = installed;
            assert!(window(app).state().origin == expected);
        }
    }

    #[test]
    fn another_installed_copy_can_be_replaced() {
        let folder = tempfile::tempdir().unwrap();
        let text = "Replace the installed JustTheDriver with this one";
        for other_copy in [false, true] {
            let mut app = app(folder.path());
            app.installed = true;
            app.other_copy = other_copy;
            let window = window(app);
            assert_eq!(window.query_by_label(text).is_some(), other_copy);
        }
    }

    #[test]
    fn safe_mode_leaves_out_the_classic_panel() {
        let folder = tempfile::tempdir().unwrap();
        for safe_mode in [false, true] {
            let mut app = app(folder.path());
            app.page = Page::Components;
            app.safe_mode = safe_mode;
            let mut window = window(app);
            click(&mut window, "All");
            let warning = window.query_by_label(install::SAFE_MODE).is_some();
            assert_eq!(warning, safe_mode);
            let app_warning = window.query_by_label(install::SAFE_MODE_APP).is_some();
            assert_eq!(app_warning, safe_mode);
            assert_eq!(window.state().choices.control_panel, !safe_mode);
        }
    }

    #[test]
    fn a_bad_package_returns_to_the_components_with_the_error() {
        let folder = tempfile::tempdir().unwrap();
        let mut app = app(folder.path());
        app.origin = Origin::File;
        app.file = folder.path().join("missing.exe").display().to_string();
        app.page = Page::Components;
        let mut window = window(app);
        click(&mut window, "Next");
        for _ in 0..100 {
            if window.state().page == Page::Components {
                break;
            }
            thread::sleep(Duration::from_millis(20));
            window.run_steps(1);
        }
        assert!(
            window
                .state()
                .error
                .as_ref()
                .unwrap()
                .contains("missing.exe")
        );
    }

    #[test]
    fn hiding_expert_tweaks_clears_them() {
        let folder = tempfile::tempdir().unwrap();
        let mut app = app(folder.path());
        app.page = Page::Tweaks;
        let mut window = window(app);
        click(&mut window, "Disable Ansel");
        click(&mut window, "Show expert tweaks");
        let app = window.state_mut();
        app.set_tweak(Tweak::DisableHdcp, true);
        app.set_tweak(Tweak::MessageInterrupts, true);
        app.choices.programs = Some(Programs::default());
        app.choices.driver.without_telemetry = true;
        window.run_steps(2);
        click(&mut window, "Show expert tweaks");
        let expected = Choices {
            options: window.state().choices.options,
            tweaks: [Tweak::DisableAnsel].into(),
            ..Default::default()
        };
        assert!(window.state().choices == expected);
    }

    #[test]
    fn adding_a_card_needs_an_unknown_id_and_a_similar_card() {
        let folder = tempfile::tempdir().unwrap();
        let mut app = app(folder.path());
        app.page = Page::Tweaks;
        app.prepared = Some(Arc::new(Prepared::sample("2783")));
        let mut window = window(app);
        let signature = "Rebuild digital signature (required by the selected options)";
        assert!(window.query_by_label(signature).is_none());
        click(&mut window, "Add hardware support");
        window.get_by_label(signature);
        window.get_by_label("Use method compatible with Easy Anti-Cheat");
        assert!(!window.state().can_continue());
        let mut choose = |device_id: &str, like: &str| {
            window.state_mut().choices.driver.hardware = Some(Hardware {
                device_id: device_id.into(),
                like: like.into(),
                inf: "nv_dispi.inf".into(),
                name: inf::DEFAULT_NAME.into(),
            });
            window.run_steps(2);
            window.state().can_continue()
        };
        assert!(!choose("ABCD", ""));
        assert!(!choose("2783", "2783"));
        assert!(choose("abcd", "2783"));
    }

    #[test]
    #[ignore = "writes the screens as pictures to the folder in JUSTTHEDRIVER_SHOTS"]
    fn draws_every_screen() {
        let target = PathBuf::from(std::env::var_os("JUSTTHEDRIVER_SHOTS").unwrap());
        let folder = tempfile::tempdir().unwrap();
        for (name, page) in [
            ("1-driver", Page::Driver),
            ("2-components", Page::Components),
            ("3-preparing", Page::Preparing),
            ("4-tweaks", Page::Tweaks),
            ("5-expert", Page::Tweaks),
            ("6-installing", Page::Installing),
            ("7-hardware", Page::Tweaks),
            ("8-ready", Page::Ready),
            ("9-finished", Page::Finished),
            ("13-saving", Page::Saving),
            ("14-other-card", Page::Driver),
            ("10-interrupts", Page::Tweaks),
            ("11-processors", Page::Tweaks),
            ("12-unknown", Page::Components),
        ] {
            let mut app = app(folder.path());
            app.page = page;
            app.expert = name == "5-expert";
            if name == "10-interrupts" || name == "11-processors" {
                app.expert = true;
                app.choices.options.unattended = true;
                app.set_tweak(Tweak::MessageInterrupts, true);
                app.choices.interrupts.policy = Some(InterruptPolicy::SpecifiedProcessors);
                app.choices.programs = Some(Programs::default());
                app.choosing_processors = name == "11-processors";
            }
            if name == "12-unknown" {
                app.unknown.insert("NewThing".into(), true);
                app.notice = Some(UNKNOWN_FOUND.into());
                app.safe_mode = true;
            }
            if name == "2-components" {
                app.described = Some("nvidia-app".into());
            }
            if name == "14-other-card" {
                app.origin = Origin::Manual;
                app.show_all = true;
                app.new_program = Some("9.0.0".into());
                app.products = Some(repeated_cards());
            }
            let card = if name == "9-finished" { "1B80" } else { "2783" };
            app.prepared = Some(Arc::new(Prepared::sample(card)));
            if name == "7-hardware" || name == "8-ready" {
                app.choices.driver.hardware = Some(Hardware {
                    device_id: "ABCD".into(),
                    like: "2783".into(),
                    inf: "nv_dispi.inf".into(),
                    name: inf::DEFAULT_NAME.into(),
                });
            }
            app.previous = Some(Choices::default());
            app.progress.start("Copying installer files", 100);
            app.progress.detail("Display.Driver");
            app.progress
                .copy(&mut &[0u8; 40][..], &mut std::io::sink())
                .unwrap();
            app.log.push("Opening the NVIDIA installer 621.47…".into());
            let mut window = window(app);
            if name == "5-expert" || name == "10-interrupts" {
                window.set_size(egui::Vec2::new(550.0, 1250.0));
                window.run_steps(3);
            }
            if name == "14-other-card" {
                window
                    .get_by_role_and_label(egui::Role::ComboBox, "For the card:")
                    .click();
                window.run_steps(5);
            }
            let picture = window.render().unwrap();
            picture.save(target.join(format!("{name}.png"))).unwrap();
            window.set_size(vec2(WINDOW.x, 424.0));
            window.run_steps(3);
            let picture = window.render().unwrap();
            let file = target.join(format!("small-{name}.png"));
            picture.save(file).unwrap();
        }
    }
}
