//! UI Lab is compiled only into the test executable, never the app.
mod check;
mod compare;
mod crop;
mod fixture;
pub(in crate::ui) mod observe;
mod registry;
mod render;

use eframe::egui;
use registry::{CaseRun, Request};
use serde::Serialize;
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    time::Instant,
};

#[derive(Serialize)]
struct CaseReport {
    request: CaseRun,
    pixels_per_point: f32,
    resolution: [u32; 2],
    geometry: &'static str,
    visual: &'static str,
    failures: Vec<check::Failure>,
    elapsed_ms: u128,
    cursor_icon: String,
    difference: Option<compare::Difference>,
    crop: Option<crop::Crop>,
    png: Option<String>,
    layout: String,
}
#[derive(Serialize)]
struct LayoutReport {
    widgets: Vec<observe::Observation>,
    texts: Vec<observe::Text>,
    paint: Vec<observe::Primitive>,
    interactive: Vec<observe::Primitive>,
}

// This local developer runner owns a newly claimed directory. Check
// existing inputs and never truncate an output. It does not sandbox an
// adversary concurrently replacing files or ancestors of that directory.
fn new_output(path: &Path) -> Result<File, String> {
    File::options()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| e.to_string())
}

fn write_json(path: &Path, value: &impl Serialize) -> Result<(), String> {
    let encoded = serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?;
    new_output(path)?
        .write_all(&encoded)
        .map_err(|e| e.to_string())
}

fn write_png(path: &Path, pixels: &[u8], size: [u32; 2]) -> Result<(), String> {
    use image::ImageEncoder;
    image::codecs::png::PngEncoder::new(new_output(path)?)
        .write_image(pixels, size[0], size[1], image::ColorType::Rgba8.into())
        .map_err(|e| e.to_string())
}

// symlink_metadata rejects existing links and special files (including
// FIFOs) before opening. The canonical leaf must stay under its already
// validated canonical parent. Bound both the opened file and bytes read.
fn read_regular_bounded(path: &Path, limit: u64) -> Result<Vec<u8>, String> {
    let meta = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if !meta.file_type().is_file()
        || !path.is_absolute()
        || path.canonicalize().map_err(|e| e.to_string())? != path
    {
        return Err("Not a regular file in the verified directory".into());
    }
    if meta.len() > limit {
        return Err("Input too large".into());
    }
    let file = File::open(path).map_err(|e| e.to_string())?;
    let opened = file.metadata().map_err(|e| e.to_string())?;
    if !opened.is_file() || opened.len() > limit {
        return Err("Invalid or oversized input".into());
    }
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > limit {
        return Err("Input too large".into());
    }
    Ok(bytes)
}

fn direct_directory(path: &Path) -> Result<PathBuf, String> {
    let metadata = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    let canonical = path.canonicalize().map_err(|e| e.to_string())?;
    if !metadata.file_type().is_dir() || canonical != path {
        return Err("Not a regular directory in the verified area".into());
    }
    Ok(canonical)
}

fn valid_run_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

fn claim_run(dir: &Path) -> Result<(), String> {
    // The launcher leaves only request.json. Reject every replay, existing
    // summary/link, or partial run. create_new also prevents two runners
    // claiming the same request; a failed run intentionally remains claimed.
    for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        if entry.file_name() != "request.json" {
            return Err("UI Lab requires a fresh run directory".into());
        }
    }
    new_output(&dir.join(".claimed"))?;
    Ok(())
}

fn run_case(
    run: &CaseRun,
    dir: &Path,
    run_root: &Path,
    mut renderer: Option<&mut render::Renderer>,
    element: Option<&str>,
    region: Option<[f32; 4]>,
) -> Result<CaseReport, String> {
    let start = Instant::now();
    let ctx = egui::Context::default();
    let mut studio = fixture::prepare(&ctx, run, run_root);
    let scale = f32::from(run.dpi) / 100.;
    ctx.set_zoom_factor(scale);
    let size = run.size();
    let mut last = None;
    let mut hover = None;
    let mut scroll_pos = None;
    let mut history = observe::History::default();
    let hover_id = match run.variant.as_str() {
        "tooltip" => Some("chrome.project"),
        "hover-search" => Some(if run.case == "settings" {
            "settings.search"
        } else {
            "logs.search"
        }),
        _ => None,
    };
    // A compact dialog intentionally scrolls its contents. Exercise the
    // real wheel in small steps and retain observations of actually visible
    // controls; fixed footer checks still use the final frame.
    let short_view = (size[1] as f32 / scale) < 420.;
    let scroll_run =
        short_view && matches!(run.case.as_str(), "run.jvm" | "run.program" | "run.java");
    let scroll_materials = run.case == "materials"
        && (run.variant == "scrolled" || short_view && run.variant == "empty");
    let scrolling = scroll_run || scroll_materials;
    let frames = if scrolling {
        24
    } else if hover_id.is_some() {
        8
    } else {
        4
    };
    fs::create_dir(dir).map_err(|e| e.to_string())?;
    for index in 0..frames {
        let mut events = if index == 3 && hover_id.is_some() {
            hover
                .map(|pos| vec![egui::Event::PointerMoved(pos)])
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        if scrolling
            && index >= 4
            && let Some(pos) = scroll_pos
        {
            events.push(egui::Event::PointerMoved(pos));
            events.push(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0., -64.),
                modifiers: egui::Modifiers::NONE,
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Wheel,
            });
        }
        if index == 0 && run.case == "workbench" && run.variant == "switcher" {
            events.insert(0, egui::Event::ModifiersChanged(egui::Modifiers::CTRL));
        }
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(size[0] as f32, size[1] as f32) / scale,
                )),
                focused: true,
                time: Some(f64::from(index) * 0.25),
                events,
                ..Default::default()
            },
            |ui| {
                // Extra layout passes may occur within one frame. Observe only the
                // most recent real pass and not the sizing pass of a modal.
                observe::begin(ui.ctx());
                fixture::draw(&mut studio, ui, run, run_root);
            },
        );
        let widgets = observe::take(&ctx);
        if let Some(id) = hover_id {
            hover = widgets
                .iter()
                .find(|r| r.id == id)
                .and_then(|r| {
                    let visible = observe::rect(r.rect).intersect(observe::rect(r.clip));
                    (visible.is_positive() && visible.is_finite()).then(|| visible.center())
                })
                .or(hover);
        }
        let texts = observe::texts(&output.shapes);
        history.record(&widgets, &texts);
        // Prefer the visible inner materials list only after enough of it is
        // reachable. Otherwise scroll its outer body first. On other compact
        // forms, use the outer viewport gutter to avoid nested controls.
        if scrolling {
            let visible = |id: &str| {
                widgets.iter().find(|r| r.id == id).and_then(|r| {
                    let clipped = observe::rect(r.rect).intersect(observe::rect(r.clip));
                    (clipped.is_positive() && clipped.is_finite()).then_some(clipped)
                })
            };
            scroll_pos = if scroll_materials {
                if run.variant == "scrolled" {
                    visible("materials.list")
                        .filter(|r| r.height() >= 24.)
                        .map(|r| r.center())
                        .or_else(|| {
                            visible("materials.body")
                                .map(|r| egui::pos2(r.left() + 2., r.center().y))
                        })
                } else {
                    visible("materials.body").map(|r| egui::pos2(r.left() + 2., r.center().y))
                }
            } else {
                visible("run.scroll.viewport").map(|r| egui::pos2(r.left() + 2., r.center().y))
            };
        }
        if let Some(renderer) = renderer.as_deref_mut() {
            renderer.upload(&output.textures_delta);
            if index + 1 < frames {
                renderer.finish_frame(&output.textures_delta);
            }
        }
        last = Some((output, widgets));
    }
    let (mut output, widgets) = last.unwrap();
    let ppp = output.pixels_per_point;
    let cursor_icon = format!("{:?}", output.platform_output.cursor_icon);
    let texts = observe::texts(&output.shapes);
    let mut failures = check::verify_with_history(run, &widgets, &texts, &history);
    if (ppp - scale).abs() > 0.001 {
        failures.push(check::Failure {
            rule: "dpi",
            element: "viewport".into(),
            detail: format!("expected {scale}, actual {ppp}"),
        });
    }
    if run.variant == "hover-search" && output.platform_output.cursor_icon != egui::CursorIcon::Text
    {
        failures.push(check::Failure {
            rule: "cursor",
            element: "search".into(),
            detail: format!("expected Text; actual {cursor_icon}"),
        });
    }
    let screen = egui::Rect::from_min_size(
        egui::Pos2::ZERO,
        egui::vec2(size[0] as f32, size[1] as f32) / ppp,
    );
    let paint = observe::primitives(&output.shapes, screen);
    let interactive = observe::interactive(&ctx, screen);
    let selection = crop::select(element, region, &widgets, &paint, &interactive, screen);
    // Always keep the catalog even if the requested element was not visible.
    write_json(
        &dir.join("layout.json"),
        &LayoutReport {
            widgets,
            texts,
            paint,
            interactive,
        },
    )?;
    let selection = selection?;
    let png = if let Some(renderer) = renderer {
        let result = renderer.capture(&ctx, output, size, &dir.join("actual.png"));
        renderer.reset();
        result?;
        Some("actual.png".into())
    } else {
        output.textures_delta.clear();
        None
    };
    let report = CaseReport {
        request: run.clone(),
        pixels_per_point: ppp,
        resolution: size,
        geometry: if failures.is_empty() {
            "pass"
        } else {
            "failed"
        },
        visual: if png.is_some() {
            "review_required"
        } else {
            "not_rendered"
        },
        failures,
        elapsed_ms: start.elapsed().as_millis(),
        cursor_icon,
        difference: None,
        crop: selection
            .map(|r| crop::write(dir, r, ppp, size))
            .transpose()?,
        png,
        layout: "layout.json".into(),
    };
    Ok(report)
}

fn validated_request() -> Result<(PathBuf, Request), String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/ui-lab");
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    let path = PathBuf::from(
        std::env::var_os("MSSTUDIO_UI_LAB_REQUEST")
            .ok_or("Use tools/ui-lab.py to create a request")?,
    );
    validate_request(&root, &path)
}

fn validate_request(root: &Path, supplied: &Path) -> Result<(PathBuf, Request), String> {
    if !supplied.is_absolute()
        || supplied.file_name().and_then(|n| n.to_str()) != Some("request.json")
        || !fs::symlink_metadata(supplied)
            .map_err(|e| e.to_string())?
            .file_type()
            .is_file()
    {
        return Err("Use an absolute, regular request.json".into());
    }
    let supplied_dir = supplied.parent().ok_or("Invalid request")?;
    let dir = supplied_dir.canonicalize().map_err(|e| e.to_string())?;
    if dir.parent() != Some(root)
        || !dir
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(valid_run_id)
    {
        return Err("Request outside target/ui-lab/<run>/request.json".into());
    }
    // A user may intentionally place target on a different local volume.
    // Once canonicalized, only this verified run path is handed to fixtures.
    // Reject a symlink alias at the run leaf itself.
    if !fs::symlink_metadata(supplied_dir)
        .map_err(|e| e.to_string())?
        .file_type()
        .is_dir()
    {
        return Err("Request run is not an ordinary directory".into());
    }
    let dir = direct_directory(&dir)?;
    let request: Request =
        serde_json::from_slice(&read_regular_bounded(&dir.join("request.json"), 65_536)?)
            .map_err(|e| e.to_string())?;
    let mut names = HashSet::new();
    if request.schema != 1
        || request.cases.is_empty()
        || request.cases.len() > 64
        || ((request.element.is_some() || request.region.is_some())
            && (!request.render || request.cases.len() != 1))
        || (request.element.is_some() && request.region.is_some())
        || request
            .element
            .as_ref()
            .is_some_and(|id| id.is_empty() || id.len() > 160)
        || request
            .against
            .as_ref()
            .is_some_and(|id| !request.render || !valid_run_id(id))
        || request.region.is_some_and(|[x, y, w, h]| {
            ![x, y, w, h].iter().all(|n| n.is_finite()) || w <= 0. || h <= 0.
        })
        || request
            .cases
            .iter()
            .any(|r| !r.validate() || !names.insert(r.directory()))
    {
        return Err("Unknown/duplicate case or invalid batch size".into());
    }
    claim_run(&dir)?;
    Ok((dir, request))
}

#[test]
#[ignore = "explicit UI Lab request generated by tools/ui-lab.py"]
fn dispatch() {
    let (dir, request) = validated_request().expect("valid UI Lab request");
    let start = Instant::now();
    let mut renderer = request
        .render
        .then(|| render::Renderer::new().expect("offscreen WGPU initialization"));
    let signature = renderer.as_ref().map(render::Renderer::signature);
    let baseline = request.against.as_ref().map(|id| {
        assert!(request.render, "Reference comparison requires render");
        let root = dir.parent().unwrap();
        let base = compare::reference(root, id).expect("valid reference");
        assert_ne!(base, dir, "cannot compare against current run");
        let meta: serde_json::Value = serde_json::from_slice(
            &read_regular_bounded(&base.join("summary.json"), 256 * 1024)
                .expect("bounded reference summary"),
        )
        .expect("valid reference summary");
        assert_eq!(
            meta["signature"].as_str(),
            signature.as_deref(),
            "incompatible reference environment"
        );
        (base, meta)
    });
    let mut reports = Vec::new();
    for run in &request.cases {
        let current = dir.join(run.directory());
        let mut result = run_case(
            run,
            &current,
            &dir,
            renderer.as_mut(),
            request.element.as_deref(),
            request.region,
        )
        .unwrap_or_else(|e| panic!("{}: {e}", run.directory()));
        if let Some((base, meta)) = &baseline {
            let compatible = meta["cases"].as_array().is_some_and(|rows| {
                rows.iter().any(|row| {
                    serde_json::from_value::<CaseRun>(row["request"].clone())
                        .ok()
                        .as_ref()
                        == Some(run)
                        && row["png"].as_str() == Some("actual.png")
                })
            });
            assert!(
                compatible,
                "reference has no matching scene {}",
                run.directory()
            );
            let reference = direct_directory(&base.join(run.directory()))
                .expect("reference scene inside verified run");
            let difference =
                compare::compare(&current, &reference, run.size()).expect("compatible PNG");
            result.visual = if difference.changed_pixels == 0 {
                "identical_to_reference"
            } else {
                "changed_review_required"
            };
            result.difference = Some(difference);
        }
        write_json(&current.join("checks.json"), &result).unwrap();
        reports.push(result);
    }
    let failed = reports.iter().filter(|r| r.geometry != "pass").count();
    let changed = reports
        .iter()
        .filter(|r| r.visual == "changed_review_required")
        .count();
    write_json(&dir.join("summary.json"),&serde_json::json!({
        "schema":1,"status":if failed>0{"failed"}else if changed>0{"review_required"}else{"pass"},"rendered":request.render,
        "signature":signature,"against":request.against,"changed":changed,
        "backend":renderer.as_ref().map(|r|&r.backend),"adapter":renderer.as_ref().map(|r|&r.adapter),
        "elapsed_ms":start.elapsed().as_millis(),"cases":reports,"failed":failed
    })).unwrap();
    assert_eq!(
        failed, 0,
        "UI Lab reported layout failures; inspect summary.json"
    );
}

#[cfg(test)]
mod isolation_tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct Area(PathBuf);

    impl Area {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let dir = std::env::temp_dir();
            loop {
                let path = dir.join(format!(
                    "msstudio-ui-lab-{}-{}",
                    std::process::id(),
                    NEXT.fetch_add(1, Ordering::Relaxed)
                ));
                match fs::create_dir(&path) {
                    Ok(()) => return Self(path.canonicalize().unwrap()),
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(error) => panic!("fixture directory: {error}"),
                }
            }
        }

        fn request(&self) -> (PathBuf, PathBuf) {
            let root = self.0.join("lab");
            fs::create_dir(&root).unwrap();
            let dir = root.join("0123456789abcdef0123456789abcdef");
            fs::create_dir(&dir).unwrap();
            let request = dir.join("request.json");
            write_json(&request, &serde_json::json!({
                "schema":1, "render":false,
                "cases":[{"case":"settings", "variant":"normal", "dpi":110, "viewport":"normal"}]
            })).unwrap();
            (root, request)
        }
    }

    impl Drop for Area {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn only_a_fresh_verified_run_can_be_claimed_once() {
        let area = Area::new();
        let (root, request) = area.request();
        let real_dir = request.parent().unwrap();
        let (claimed, _) = validate_request(&root, &request).unwrap();
        assert_eq!(claimed, real_dir);
        assert!(real_dir.join(".claimed").is_file());
        assert!(validate_request(&root, &request).is_err());
        let elsewhere = area.0.join("request.json");
        fs::copy(&request, &elsewhere).unwrap();
        assert!(validate_request(&root, &elsewhere).is_err());
        assert!(!area.0.join(".claimed").exists());
    }

    #[test]
    fn existing_outputs_and_hardlinks_are_never_truncated() {
        let area = Area::new();
        let (root, request) = area.request();
        let dir = request.parent().unwrap();
        let outside = area.0.join("synthetic-original");
        new_output(&outside)
            .unwrap()
            .write_all(b"unchanged")
            .unwrap();
        let existing = dir.join("summary.json");
        fs::hard_link(&outside, &existing).unwrap();
        assert!(validate_request(&root, &request).is_err());
        assert!(write_json(&existing, &serde_json::json!({"different": true})).is_err());
        assert_eq!(fs::read(&outside).unwrap(), b"unchanged");
        assert!(!dir.join(".claimed").exists());
    }

    #[cfg(unix)]
    #[test]
    fn request_and_reference_leaf_aliases_are_rejected() {
        use std::os::unix::fs::symlink;
        let area = Area::new();
        let (root, request) = area.request();
        let alias = area.0.join("request.json");
        symlink(&request, &alias).unwrap();
        assert!(validate_request(&root, &alias).is_err());
        let target = area.0.join("synthetic-original");
        new_output(&target)
            .unwrap()
            .write_all(b"unchanged")
            .unwrap();
        let dir = request.parent().unwrap();
        let reference = dir.join("actual.png");
        symlink(&target, &reference).unwrap();
        assert!(read_regular_bounded(&reference, 64).is_err());
        assert!(write_png(&reference, &[0; 4], [1, 1]).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"unchanged");
        assert!(!dir.join(".claimed").exists());
    }

    #[test]
    fn bounded_inputs_and_png_outputs_roundtrip_without_overwrite() {
        let area = Area::new();
        let path = area.0.join("payload");
        new_output(&path).unwrap().write_all(b"12345").unwrap();
        assert_eq!(read_regular_bounded(&path, 5).unwrap(), b"12345");
        assert!(read_regular_bounded(&path, 4).is_err());
        assert!(read_regular_bounded(&area.0, 100).is_err());
        let path = area.0.join("frame.png");
        let pixels = [0, 0, 0, 255, 255, 1, 2, 255];
        write_png(&path, &pixels, [2, 1]).unwrap();
        assert_eq!(compare::read_png(&path, [2, 1]).unwrap().as_raw(), &pixels);
        assert!(compare::read_png(&path, [1, 1]).is_err());
        assert!(write_png(&path, &[0; 4], [1, 1]).is_err());
        assert_eq!(compare::read_png(&path, [2, 1]).unwrap().as_raw(), &pixels);
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn fifo_is_rejected_before_it_can_block_a_reader() {
        use rustix::fs::{CWD, FileType, Mode, mknodat};
        let area = Area::new();
        let fifo = area.0.join("synthetic-pipe");
        mknodat(CWD, &fifo, FileType::Fifo, Mode::RUSR | Mode::WUSR, 0).unwrap();
        assert!(read_regular_bounded(&fifo, 64).is_err());
    }
}
