//! Windows startup diagnostics. The self-test uses the production egui Glow painter.
use std::sync::atomic::{AtomicBool, Ordering};

struct GraphicsLog;
impl log::Log for GraphicsLog {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.target().starts_with("eframe::native::glow_integration")
            || matches!(metadata.target(), "egui_glow::painter" | "egui_glow::shader_version" | "egui_glow::vao")
    }

    fn log(&self, record: &log::Record<'_>) {
        if self.enabled(record.metadata()) {
            let text = record.args().to_string();
            if text == "WGL context selected: desktop GL 2.1 compatibility" {
                COMPAT_SELECTED.store(true, Ordering::Relaxed);
            }
            if record.level() <= log::Level::Warn || text.starts_with("WGL context")
                || text.contains("opengl renderer:") || text.starts_with("Shader header:")
                || text.starts_with("Shader version:") || text.starts_with("SRGB ")
                || text.starts_with("VAO ")
            {
                crate::app::log_line_raw(&text);
            }
        }
    }

    fn flush(&self) {}
}

pub fn init() {
    if log::set_logger(&GraphicsLog).is_ok() {
        log::set_max_level(log::LevelFilter::Debug);
    }
}

struct TestFrame;
static COMPAT_SELECTED: AtomicBool = AtomicBool::new(false);
static PASSED: AtomicBool = AtomicBool::new(false);

impl eframe::App for TestFrame {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        let screen = ctx.screen_rect();
        let painter = ctx.layer_painter(egui::LayerId::background());
        let mut left = screen;
        left.max.x = screen.center().x;
        painter.rect_filled(screen, 0.0, egui::Color32::GREEN);
        painter.rect_filled(left, 0.0, egui::Color32::RED);
        let samples = ctx.input(|input| input.events.iter().find_map(|event| {
            if let egui::Event::Screenshot { image, .. } = event {
                let [w, h] = image.size;
                if w >= 4 && h >= 2 {
                    return Some((image[(w / 4, h / 2)], image[(w * 3 / 4, h / 2)]));
                }
            }
            None
        }));
        if let Some((left, right)) = samples {
            let ok = left.r() > 240 && left.g() < 16 && left.b() < 16
                && right.g() > 240 && right.r() < 16 && right.b() < 16;
            crate::app::log_line_raw(&format!("egui framebuffer: left={left:?} right={right:?} pass={ok}"));
            PASSED.store(ok, Ordering::Relaxed);
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else {
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
            ctx.request_repaint();
        }
    }
}

pub fn selftest() -> ! {
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(30));
        crate::app::log_line_raw("GRAPHICS_SELFTEST_FAIL timeout waiting for egui framebuffer");
        std::process::exit(2);
    });
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([240.0, 120.0]),
        ..Default::default()
    };
    let result = eframe::run_native("Qingzhou graphics test", options, Box::new(|_| Ok(Box::new(TestFrame))));
    if let Err(err) = result {
        crate::app::log_line_raw(&format!("GRAPHICS_SELFTEST_FAIL {err}"));
        std::process::exit(1);
    }
    if std::env::args_os().any(|a| a == "--graphics-compat-selftest")
        && !COMPAT_SELECTED.load(Ordering::Relaxed)
    {
        crate::app::log_line_raw("GRAPHICS_SELFTEST_FAIL desktop compatibility request was not selected");
        std::process::exit(1);
    }
    if PASSED.load(Ordering::Relaxed) {
        crate::app::log_line_raw("GRAPHICS_SELFTEST_OK");
        std::process::exit(0);
    }
    crate::app::log_line_raw("GRAPHICS_SELFTEST_FAIL missing or incorrect egui pixels");
    std::process::exit(1);
}
