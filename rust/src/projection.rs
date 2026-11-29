//! Patterson cylindrical projection (projection.py): map units, x 0..WIDTH, y from TOP.

use crate::py;

const C1: f64 = 1.0148;
const C2: f64 = 0.23185;
const C3: f64 = -0.14499;
const C4: f64 = 0.02406;
const TOP: f64 = 84.0;
const BOTTOM: f64 = -60.0;
const WIDTH: f64 = 1000.0;

fn raw(lon: f64, lat: f64) -> (f64, f64) {
    let phi = lat.clamp(BOTTOM, TOP).to_radians();
    // powf, not powi: Python's `phi ** 5` is C's pow()
    (lon.to_radians(), C1 * phi + C2 * phi.powf(5.0) + C3 * phi.powf(7.0) + C4 * phi.powf(9.0))
}

pub fn project(lon: f64, lat: f64) -> (f64, f64) {
    let x_max = std::f64::consts::PI;
    let y_top = raw(0.0, TOP).1;
    let scale = WIDTH / (2.0 * x_max);
    let (x, y) = raw(lon, lat);
    (py::round((x + x_max) * scale, 2), py::round((y_top - y) * scale, 2))
}
