//! r156: オフラインで Sleepy の表情と 3 種の反応（Bounce・Fluster・Nod-off）を PNG に描き出す確かめ用の例。
//!
//! 使い方:
//!   cargo run -p desk_companion_app --example expr_preview -- \
//!     --core-lib PATH --model PATH --out DIR [--size 400x500] [--frames 8] [--idle PATH] [--upper 0.4]

use std::path::{Path, PathBuf};

use desk_companion_l2d::ambient::Ambient;
use desk_companion_l2d::emotion::{self, Emotion};
use desk_companion_l2d::model::{Framing, L2dModel};
use desk_companion_l2d::params::{from_state_with, Profile, Smoother};
use desk_companion_l2d::raster::Canvas;
use desk_companion_l2d::react::{ReactionKind, Reactor};
use desk_companion_proto::state::{DisplayState, MouthShape};

struct Opts {
    core_lib: PathBuf,
    model: PathBuf,
    out_dir: PathBuf,
    idle: Option<PathBuf>,
    w: usize,
    h: usize,
    frames: usize,
    upper: f32,
}

fn usage() -> ! {
    eprintln!(
        "使い方: expr_preview --core-lib PATH --model PATH --out DIR [--size 400x500] [--frames 8] [--idle PATH] [--upper 0.4]"
    );
    std::process::exit(2);
}

fn parse_args() -> Opts {
    let args: Vec<String> = std::env::args().collect();
    let mut core_lib: Option<PathBuf> = None;
    let mut model: Option<PathBuf> = None;
    let mut out_dir: Option<PathBuf> = None;
    let mut idle: Option<PathBuf> = None;
    let mut w = 400usize;
    let mut h = 500usize;
    let mut frames = 8usize;
    let mut upper = 0.4f32;

    let mut i = 1;
    while i < args.len() {
        let v = args.get(i + 1).cloned().unwrap_or_else(|| usage());
        match args[i].as_str() {
            "--core-lib" | "--core" => core_lib = Some(PathBuf::from(v)),
            "--model" => model = Some(PathBuf::from(v)),
            "--out" => out_dir = Some(PathBuf::from(v)),
            "--idle" => idle = Some(PathBuf::from(v)),
            "--size" => {
                let (sw, sh) = v.split_once('x').unwrap_or_else(|| usage());
                w = sw.parse().unwrap_or_else(|_| usage());
                h = sh.parse().unwrap_or_else(|_| usage());
            }
            "--frames" => frames = v.parse::<usize>().unwrap_or_else(|_| usage()).max(1),
            "--upper" => upper = v.parse().unwrap_or_else(|_| usage()),
            _ => usage(),
        }
        i += 2;
    }

    Opts {
        core_lib: core_lib.unwrap_or_else(|| usage()),
        model: model.unwrap_or_else(|| usage()),
        out_dir: out_dir.unwrap_or_else(|| usage()),
        idle,
        w,
        h,
        frames,
        upper,
    }
}

fn save_png(path: &Path, canvas: &Canvas) -> Result<(), String> {
    let file = std::fs::File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut enc = png::Encoder::new(
        std::io::BufWriter::new(file),
        canvas.width as u32,
        canvas.height as u32,
    );
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().map_err(|e| format!("png header: {e}"))?;
    writer
        .write_image_data(&canvas.to_rgba8())
        .map_err(|e| format!("png write: {e}"))
}

struct Scene<'a> {
    m: &'a mut L2dModel,
    canvas: &'a mut Canvas,
    framing: Framing,
}

struct AnimState {
    smoother: Smoother,
    ambient: Ambient,
    reactor: Reactor,
}

impl AnimState {
    fn new(model: &mut L2dModel) -> Self {
        model.reset_physics();
        Self {
            smoother: Smoother::default(),
            ambient: Ambient::with_seed(156),
            reactor: Reactor::with_seed(156),
        }
    }
}

fn step_and_render(
    scene: &mut Scene<'_>,
    anim: &mut AnimState,
    emotion: Emotion,
    idle_sleepy: bool,
    dt: f32,
) {
    let st = DisplayState {
        visible: true,
        expression: emotion.expression(),
        mouth: MouthShape::Closed,
        ..DisplayState::default()
    };
    let mut target = from_state_with(&st, Profile::Rich);
    emotion::apply(&mut target, emotion);
    if idle_sleepy {
        emotion::apply_idle_sleepy(&mut target);
    }
    let mut set = anim.smoother.step(&target, dt);
    set.values.extend(anim.ambient.step(dt, st.mouth, emotion));
    set.values.extend(anim.reactor.step_over(dt, &set.values));
    scene.m.update(dt, &set);
    scene.m.render(scene.canvas, [0.93, 0.95, 0.97], scene.framing);
}

fn render_face(
    scene: &mut Scene<'_>,
    emotion: Emotion,
    idle_sleepy: bool,
    out_path: &Path,
) -> Result<(), String> {
    let mut anim = AnimState::new(scene.m);
    for _ in 0..30 {
        step_and_render(scene, &mut anim, emotion, idle_sleepy, 1.0 / 60.0);
    }
    save_png(out_path, scene.canvas)?;
    println!("wrote {}", out_path.display());
    Ok(())
}

fn render_reaction(
    scene: &mut Scene<'_>,
    out_dir: &Path,
    prefix: &str,
    emotion: Emotion,
    kind: ReactionKind,
    n_frames: usize,
) -> Result<(), String> {
    let mut anim = AnimState::new(scene.m);
    let dt = 1.0 / 60.0;
    for _ in 0..20 {
        step_and_render(scene, &mut anim, emotion, false, dt);
    }
    anim.reactor.trigger(kind);

    let total_steps = 165usize; // 2.75 秒分（最長 2.6 秒の反応が収まる）
    let mut picks: Vec<usize> = (0..n_frames)
        .map(|k| {
            if n_frames == 1 {
                total_steps / 2
            } else {
                1 + k * (total_steps - 1) / (n_frames - 1)
            }
        })
        .collect();
    picks.dedup();

    let mut out_idx = 0usize;
    for step in 1..=total_steps {
        step_and_render(scene, &mut anim, emotion, false, dt);
        if picks.contains(&step) {
            let p = out_dir.join(format!("{prefix}_{out_idx:02}.png"));
            save_png(&p, scene.canvas)?;
            println!("wrote {}", p.display());
            out_idx += 1;
        }
    }
    Ok(())
}

fn main() -> Result<(), String> {
    let opts = parse_args();
    std::fs::create_dir_all(&opts.out_dir).map_err(|e| format!("mkdir: {e}"))?;
    let (mut model, _rep) =
        L2dModel::load(&opts.core_lib, &opts.model, 2, opts.idle.as_deref())?;
    let framing = if opts.upper >= 1.0 {
        Framing::Full
    } else {
        Framing::Upper(opts.upper)
    };
    let mut canvas = Canvas::new(opts.w, opts.h);
    let mut scene = Scene {
        m: &mut model,
        canvas: &mut canvas,
        framing,
    };

    render_face(
        &mut scene,
        Emotion::Sleepy,
        false,
        &opts.out_dir.join("sleepy_face.png"),
    )?;
    render_face(
        &mut scene,
        Emotion::Calm,
        true,
        &opts.out_dir.join("idle_sleepy_face.png"),
    )?;
    render_reaction(
        &mut scene,
        &opts.out_dir,
        "bounce",
        Emotion::Happy,
        ReactionKind::Bounce,
        opts.frames,
    )?;
    render_reaction(
        &mut scene,
        &opts.out_dir,
        "fluster",
        Emotion::Troubled,
        ReactionKind::Fluster,
        opts.frames,
    )?;
    render_reaction(
        &mut scene,
        &opts.out_dir,
        "nod_off",
        Emotion::Sleepy,
        ReactionKind::NodOff,
        opts.frames,
    )?;
    Ok(())
}
