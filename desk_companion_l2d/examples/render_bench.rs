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
    let t0 = Instant::now();
    for _ in 0..frames {
        let mut set = from_state_with(&st, Profile::Rich);
        set.values.extend(amb.step(dt, MouthShape::Closed, Emotion::Calm));
        m.update(dt, &set);
        let fs = m.render(&mut c, [0.93, 0.95, 0.97], framing);
        render_us += fs.render_us;
        for p in &c.px {
            for x in p {
                hash = (hash ^ x.to_bits() as u64).wrapping_mul(0x100_0000_01b3);
            }
        }
    }
    let wall = t0.elapsed();
    println!(
        "frames {frames} size {w}x{h} render_avg_us {} wall_ms {} hash {hash:016x}",
        render_us / frames as u128,
        wall.as_millis()
    );
}
