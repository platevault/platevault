use skymath::{dark_sky_photons, moon_photons, passband_moon_to_sky, MoonGeometry, SkyParams};

fn main() {
    let sqm: f64 = std::env::args().nth(1).unwrap().parse().unwrap();
    let cases: Vec<(&str, Vec<(f64, f64)>)> = vec![
        ("B", vec![(440.0, 94.0)]),
        ("V", vec![(551.0, 88.0)]),
        ("R", vec![(641.0, 138.0)]),
        ("L", vec![(550.0, 300.0)]),
        ("Ha7", vec![(656.28, 7.0)]),
        ("Ha3", vec![(656.28, 3.0)]),
        ("OIII7", vec![(500.7, 7.0)]),
        ("Hb7", vec![(486.1, 7.0)]),
        ("HeII7", vec![(468.6, 7.0)]),
        ("SII7", vec![(672.4, 7.0)]),
        ("NII7", vec![(658.4, 7.0)]),
        ("OI7", vec![(630.0, 7.0)]),
        ("NaD7", vec![(589.3, 7.0)]),
        ("ArIII7", vec![(713.6, 7.0)]),
        ("duo", vec![(656.28, 15.0), (500.7, 35.0)]),
        ("tri", vec![(656.28, 10.0), (500.7, 24.0), (486.1, 24.0)]),
        ("lextreme", vec![(656.28, 7.0), (500.7, 7.0)]),
    ];
    let geos = [
        ("full_10", 10.0, 0.0),
        ("full_30", 30.0, 0.0),
        ("full_60", 60.0, 0.0),
        ("full_85", 85.0, 0.0),
        ("sun90_30", 30.0, 90.0),
        ("sun90_85", 85.0, 90.0),
        ("sun135_30", 30.0, 45.0),
        ("sun135_85", 85.0, 45.0),
    ];
    let mut p = SkyParams::default(); p.opposition_surge = std::env::args().nth(2).is_some();
    println!("geo,case,ratio,moon_int,sky_int");
    for (g, sep, alpha) in geos {
        let geo = MoonGeometry { separation_deg: sep, phase_angle_deg: alpha, moon_zenith_deg: 45.0, target_zenith_deg: 45.0 };
        for (name, bands) in &cases {
            let ratio = passband_moon_to_sky(bands, &geo, sqm, &p).unwrap();
            // moon and dark integrals at 0.5 nm steps over merged windows (no Ha/OH extras)
            let mut edges: Vec<(f64, f64)> = bands.iter().map(|&(c, w)| (c - w / 2.0, c + w / 2.0)).collect();
            edges.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut merged: Vec<(f64, f64)> = vec![];
            for (lo, hi) in edges {
                match merged.last_mut() { Some(l) if lo <= l.1 => l.1 = l.1.max(hi), _ => merged.push((lo, hi)) }
            }
            let (mut m, mut s) = (0.0, 0.0);
            for (lo, hi) in merged {
                let n = ((hi - lo) / 0.5).ceil().max(1.0) as usize;
                let dl = (hi - lo) / n as f64;
                for i in 0..n {
                    let l = lo + dl * (i as f64 + 0.5);
                    m += moon_photons(l, &geo, &p).unwrap() * dl;
                    s += dark_sky_photons(l, sqm).unwrap() * dl;
                }
            }
            println!("{g},{name},{ratio},{m},{s}");
        }
    }
}
