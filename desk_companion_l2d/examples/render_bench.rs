use desk_companion_l2d::ambient::Ambient;
use desk_companion_l2d::emotion::Emotion;
use desk_companion_l2d::model::{Framing, L2dModel};
use desk_companion_l2d::params::{from_state_with, Profile};
use desk_companion_l2d::raster::Canvas;
use desk_companion_proto::state::{DisplayState, MouthShape};
use std::path::PathBuf;
use std::time::Instant;

fn main() {
    let mut core = None;
    let mut model = None;
    let mut idle = None;
    let mut threads = None;
    let mut dirty_stats = false;
    let (mut w, mut h, mut frames, mut shrink, mut upper) = (480usize, 600usize, 300usize, 1u32, None);
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        let mut v = || it.next().expect("value");
        match a.as_str() {
            "--core" => core = Some(PathBuf::from(v())),
            "--model" => model = Some(PathBuf::from(v())),
            "--idle" => idle = Some(PathBuf::from(v())),
            "--w" => w = v().parse().unwrap(),
            "--h" => h = v().parse().unwrap(),
            "--frames" => frames = v().parse().unwrap(),
            "--shrink" => shrink = v().parse().unwrap(),
            "--threads" => threads = Some(v().parse::<usize>().unwrap()),
            "--upper" => upper = Some(v().parse::<f32>().unwrap()),
            "--dirty-stats" => dirty_stats = true,
            o => panic!("unknown {o}"),
        }
    }
    let (mut m, _) = L2dModel::load(
        &core.expect("--core"),
        &model.expect("--model"),
        shrink,
        idle.as_deref(),
    )
    .unwrap();
    if let Some(n) = threads {
        m.set_render_threads(n);
    }
    let framing = upper.map_or(Framing::Full, Framing::Upper);
    let mut c = Canvas::new(w, h);
    let mut amb = Ambient::with_seed(7);
    let st = DisplayState::default();
    let dt = 1.0 / 15.0;
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    let mut render_us = 0u128;
    let (mut pixels, mut drawn, mut masks) = (0usize, 0usize, 0usize);
    let mut prev: Vec<(desk_companion_l2d::model::DrawableDump, Vec<(f32, f32)>)> = Vec::new();
    let (mut changed_sum, mut area_sum, mut rows_sum) = (0usize, 0f64, 0f64);
    let t0 = Instant::now();
    for _ in 0..frames {
        let mut set = from_state_with(&st, Profile::Rich);
        set.values.extend(amb.step(dt, MouthShape::Closed, Emotion::Calm));
        m.update(dt, &set);
        if dirty_stats {
            let now: Vec<_> = m
                .drawable_full()
                .into_iter()
                .enumerate()
                .map(|(i, d)| (d, m.on_screen(i, w, h, framing)))
                .collect();
            let mut rect: Option<(f32, f32, f32, f32)> = None;
            let mut changed = 0;
            for (i, (d, pts)) in now.iter().enumerate() {
                let old = prev.get(i);
                if old.is_some_and(|o| &o.0 == d) {
                    continue;
                }
                let was = old.is_some_and(|o| o.0.opacity > 0.001);
                if d.opacity <= 0.001 && !was {
                    continue;
                }
                changed += 1;
                let olds = old.map(|o| &o.1[..]).unwrap_or(&[]);
                for &(x, y) in pts.iter().chain(olds) {
                    rect = Some(match rect {
                        None => (x, y, x, y),
                        Some((a, b, cc, e)) => (a.min(x), b.min(y), cc.max(x), e.max(y)),
                    });
                }
            }
            if !prev.is_empty() {
                changed_sum += changed;
                if let Some((x0, y0, x1, y1)) = rect {
                    let cx = (x1.min(w as f32) - x0.max(0.0)).max(0.0) as f64;
                    let cy = (y1.min(h as f32) - y0.max(0.0)).max(0.0) as f64;
                    area_sum += cx * cy / (w * h) as f64;
                    rows_sum += cy / h as f64;
                }
            }
            prev = now;
        }
        let fs = m.render(&mut c, [0.93, 0.95, 0.97], framing);
        render_us += fs.render_us;
        pixels += fs.pixels;
        drawn += fs.drawn;
        masks += fs.masks_built;
        for p in &c.px {
            for x in p {
                hash = (hash ^ x.to_bits() as u64).wrapping_mul(0x100_0000_01b3);
            }
        }
    }
    let wall = t0.elapsed();
    if dirty_stats && frames > 1 {
        let n = (frames - 1) as f64;
        println!(
            "dirty changed_avg {:.1} drawables {} rect_area {:.3} rows {:.3}",
            changed_sum as f64 / n,
            prev.len(),
            area_sum / n,
            rows_sum / n
        );
    }
    println!(
        "frames {frames} size {w}x{h} render_avg_us {} wall_ms {} hash {hash:016x} pixels_avg {} overdraw {:.2} drawn_avg {} masks_avg {}",
        render_us / frames as u128,
        wall.as_millis(),
        pixels / frames,
        pixels as f64 / frames as f64 / (w * h) as f64,
        drawn / frames,
        masks / frames
    );
}
