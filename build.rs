use std::{env, fs, path::PathBuf};

// 同一条折线旋转半圈构成往返通道。小图标加粗，减少托盘缩放造成的细线丢失。
fn arrow(x: f64, y: f64, weight: f64) -> bool {
    let line = |ax: f64, ay: f64, bx: f64, by: f64| {
        let (dx, dy) = (bx - ax, by - ay);
        let t = (((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy)).clamp(0., 1.);
        (x - ax - t * dx).hypot(y - ay - t * dy) <= weight
    };
    line(19., 46., 31., 34.)
        || line(31., 34., 76., 34.)
        || line(63., 21., 76., 34.)
        || line(63., 47., 76., 34.)
}
fn pixel(x: f64, y: f64, n: usize) -> [f64; 4] {
    let rim = 22.
        - ((x - 50.).abs() - 25.)
            .max(0.)
            .hypot(((y - 50.).abs() - 25.).max(0.));
    if rim < 0. {
        return [0.; 4];
    }
    let weight = if n <= 24 { 5.4 } else { 4.6 };
    if arrow(x, y, weight) {
        return [255., 255., 255., 255.];
    }
    if arrow(100. - x, 100. - y, weight) {
        return [78., 255., 235., 255.];
    }
    let light = (1. - y / 100.).powi(2);
    let glow = (-((x - 16.).powi(2) + (y - 12.).powi(2)) / 2100.).exp();
    let edge = if rim < 1.6 { 55. * light } else { 0. };
    [
        14. + light * 54. + edge,
        35. + glow * 104. + edge,
        93. + light * 110. + x * 0.55 + edge,
        255.,
    ]
}
fn bitmap(n: usize) -> Vec<u8> {
    let mut out = Vec::new();
    for d in [40, n as u32, 2 * n as u32, 0x00200001, 0, 0, 0, 0, 0, 0] {
        out.extend(d.to_le_bytes())
    }
    for y in (0..n).rev() {
        for x in 0..n {
            let mut sum = [0.; 4];
            for j in 0..4 {
                for i in 0..4 {
                    let scale = |k: usize| (k as f64 + 0.5) * 25. / n as f64;
                    let rgba = pixel(scale(x * 4 + i), scale(y * 4 + j), n);
                    for (s, c) in sum.iter_mut().zip(rgba) {
                        *s += c;
                    }
                }
            }
            let count = (sum[3] / 255.).max(1.);
            for i in [2, 1, 0] {
                out.push((sum[i] / count).round() as u8)
            }
            out.push((sum[3] / 16.).round() as u8);
        }
    }
    out.resize(out.len() + n * n.div_ceil(32) * 4, 0);
    out
}
// Win32 二进制资源头，直接交给 MSVC 链接器，运行时无需外置图标文件。
fn resource(dst: &mut Vec<u8>, kind: u16, id: u16, body: &[u8]) {
    dst.extend((body.len() as u32).to_le_bytes());
    for v in [
        32,
        0,
        0xffff,
        kind,
        0xffff,
        id,
        0,
        0,
        if kind == 0 { 0 } else { 0x1030 },
        0,
        0,
        0,
        0,
        0,
    ] {
        dst.extend(v.to_le_bytes())
    }
    dst.extend(body);
    while dst.len() % 4 != 0 {
        dst.push(0)
    }
}
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let dir = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256];
    let mut res = vec![];
    resource(&mut res, 0, 0, &[]);
    let mut group = vec![0, 0, 1, 0, sizes.len() as u8, 0];
    for (i, n) in sizes.into_iter().enumerate() {
        let id = i as u16 + 1;
        let data = bitmap(n);
        group.extend([n as u8, n as u8, 0, 0, 1, 0, 32, 0]);
        group.extend((data.len() as u32).to_le_bytes());
        group.extend(id.to_le_bytes());
        resource(&mut res, 3, id, &data);
    }
    resource(&mut res, 14, 101, &group);
    let path = dir.join("gateway.res");
    fs::write(&path, res).unwrap();
    println!(
        "cargo:rustc-link-arg-bin=openai-local-gateway={}",
        path.display()
    );
}
