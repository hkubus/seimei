//! Pure-Rust port of material-color-utilities 0.4.0 (web/mcu.js): HCT, TonalPalette, and SchemeTonalSpot (2021 spec).

use std::f64::consts::PI;
use std::sync::LazyLock;

const WHITE_POINT_D65: [f64; 3] = [95.047, 100.0, 108.883];

const SCALED_DISCOUNT_FROM_LINRGB: [[f64; 3]; 3] = [
    [0.001200833568784504, 0.002389694492170889, 0.0002795742885861124],
    [0.0005891086651375999, 0.0029785502573438758, 0.0003270666104008398],
    [0.00010146692491640572, 0.0005364214359186694, 0.0032979401770712076],
];

const LINRGB_FROM_SCALED_DISCOUNT: [[f64; 3]; 3] = [
    [1373.2198709594231, -1100.4251190754821, -7.278681089101213],
    [-271.815969077903, 559.6580465940733, -32.46047482791194],
    [1.9622899599665666, -57.173814538844006, 308.7233197812385],
];

const Y_FROM_LINRGB: [f64; 3] = [0.2126, 0.7152, 0.0722];

const CRITICAL_PLANES: [f64; 255] = [
    0.015176349177441876,
    0.045529047532325624,
    0.07588174588720938,
    0.10623444424209313,
    0.13658714259697685,
    0.16693984095186062,
    0.19729253930674434,
    0.2276452376616281,
    0.2579979360165119,
    0.28835063437139563,
    0.3188300904430532,
    0.350925934958123,
    0.3848314933096426,
    0.42057480301049466,
    0.458183274052838,
    0.4976837250274023,
    0.5391024159806381,
    0.5824650784040898,
    0.6277969426914107,
    0.6751227633498623,
    0.7244668422128921,
    0.775853049866786,
    0.829304845476233,
    0.8848452951698498,
    0.942497089126609,
    1.0022825574869039,
    1.0642236851973577,
    1.1283421258858297,
    1.1946592148522128,
    1.2631959812511864,
    1.3339731595349034,
    1.407011200216447,
    1.4823302800086415,
    1.5599503113873272,
    1.6398909516233677,
    1.7221716113234105,
    1.8068114625156377,
    1.8938294463134073,
    1.9832442801866852,
    2.075074464868551,
    2.1693382909216234,
    2.2660538449872063,
    2.36523901573795,
    2.4669114995532007,
    2.5710888059345764,
    2.6777882626779785,
    2.7870270208169257,
    2.898822059350997,
    3.0131901897720907,
    3.1301480604002863,
    3.2497121605402226,
    3.3718988244681087,
    3.4967242352587946,
    3.624204428461639,
    3.754355295633311,
    3.887192587735158,
    4.022731918402185,
    4.160988767090289,
    4.301978482107941,
    4.445716283538092,
    4.592217266055746,
    4.741496401646282,
    4.893568542229298,
    5.048448422192488,
    5.20615066083972,
    5.3666897647573375,
    5.5300801301023865,
    5.696336044816294,
    5.865471690767354,
    6.037501145825082,
    6.212438385869475,
    6.390297286737924,
    6.571091626112461,
    6.7548350853498045,
    6.941541251256611,
    7.131223617812143,
    7.323895587840543,
    7.5195704746346665,
    7.7182615035334345,
    7.919981813454504,
    8.124744458384042,
    8.332562408825165,
    8.543448553206703,
    8.757415699253682,
    8.974476575321063,
    9.194643831691977,
    9.417930041841839,
    9.644347703669503,
    9.873909240696694,
    10.106627003236781,
    10.342513269534024,
    10.58158024687427,
    10.8238400726681,
    11.069304815507364,
    11.317986476196008,
    11.569896988756009,
    11.825048221409341,
    12.083451977536606,
    12.345119996613247,
    12.610063955123938,
    12.878295467455942,
    13.149826086772048,
    13.42466730586372,
    13.702830557985108,
    13.984327217668513,
    14.269168601521828,
    14.55736596900856,
    14.848930523210871,
    15.143873411576273,
    15.44220572664832,
    15.743938506781891,
    16.04908273684337,
    16.35764934889634,
    16.66964922287304,
    16.985093187232053,
    17.30399201960269,
    17.62635644741625,
    17.95219714852476,
    18.281524751807332,
    18.614349837764564,
    18.95068293910138,
    19.290534541298456,
    19.633915083172692,
    19.98083495742689,
    20.331304511189067,
    20.685334046541502,
    21.042933821039977,
    21.404114048223256,
    21.76888489811322,
    22.137256497705877,
    22.50923893145328,
    22.884842241736916,
    23.264076429332462,
    23.6469514538663,
    24.033477234264016,
    24.42366364919083,
    24.817520537484558,
    25.21505769858089,
    25.61628489293138,
    26.021211842414342,
    26.429848230738664,
    26.842203703840827,
    27.258287870275353,
    27.678110301598522,
    28.10168053274597,
    28.529008062403893,
    28.96010235337422,
    29.39497283293396,
    29.83362889318845,
    30.276079891419332,
    30.722335150426627,
    31.172403958865512,
    31.62629557157785,
    32.08401920991837,
    32.54558406207592,
    33.010999283389665,
    33.4802739966603,
    33.953417292456834,
    34.430438229418264,
    34.911345834551085,
    35.39614910352207,
    35.88485700094671,
    36.37747846067349,
    36.87402238606382,
    37.37449765026789,
    37.87891309649659,
    38.38727753828926,
    38.89959975977785,
    39.41588851594697,
    39.93615253289054,
    40.460400508064545,
    40.98864111053629,
    41.520882981230194,
    42.05713473317016,
    42.597404951718396,
    43.141702194811224,
    43.6900349931913,
    44.24241185063697,
    44.798841244188324,
    45.35933162437017,
    45.92389141541209,
    46.49252901546552,
    47.065252796817916,
    47.64207110610409,
    48.22299226451468,
    48.808024568002054,
    49.3971762874833,
    49.9904556690408,
    50.587870934119984,
    51.189430279724725,
    51.79514187861014,
    52.40501387947288,
    53.0190544071392,
    53.637271562750364,
    54.259673423945976,
    54.88626804504493,
    55.517063457223934,
    56.15206766869424,
    56.79128866487574,
    57.43473440856916,
    58.08241284012621,
    58.734331877617365,
    59.39049941699807,
    60.05092333227251,
    60.715611475655585,
    61.38457167773311,
    62.057811747619894,
    62.7353394731159,
    63.417162620860914,
    64.10328893648692,
    64.79372614476921,
    65.48848194977529,
    66.18756403501224,
    66.89098006357258,
    67.59873767827808,
    68.31084450182222,
    69.02730813691093,
    69.74813616640164,
    70.47333615344107,
    71.20291564160104,
    71.93688215501312,
    72.67524319850172,
    73.41800625771542,
    74.16517879925733,
    74.9167682708136,
    75.67278210128072,
    76.43322770089146,
    77.1981124613393,
    77.96744375590167,
    78.74122893956174,
    79.51947534912904,
    80.30219030335869,
    81.08938110306934,
    81.88105503125999,
    82.67721935322541,
    83.4778813166706,
    84.28304815182372,
    85.09272707154808,
    85.90692527145302,
    86.72564993000343,
    87.54890820862819,
    88.3767072518277,
    89.2090541872801,
    90.04595612594655,
    90.88742016217518,
    91.73345337380438,
    92.58406282226491,
    93.43925555268066,
    94.29903859396902,
    95.16341895893969,
    96.03240364439274,
    96.9059996312159,
    97.78421388448044,
    98.6670533535366,
    99.55452497210776,
];

fn signum(num: f64) -> f64 {
    if num == 0.0 { 0.0 } else { num.signum() }
}

fn lerp(start: f64, stop: f64, amount: f64) -> f64 {
    (1.0 - amount) * start + amount * stop
}

fn sanitize_degrees(deg: f64) -> f64 {
    deg.rem_euclid(360.0)
}

fn matrix_multiply(row: [f64; 3], m: [[f64; 3]; 3]) -> [f64; 3] {
    [
        row[0] * m[0][0] + row[1] * m[0][1] + row[2] * m[0][2],
        row[0] * m[1][0] + row[1] * m[1][1] + row[2] * m[1][2],
        row[0] * m[2][0] + row[1] * m[2][1] + row[2] * m[2][2],
    ]
}

pub fn argb_from_rgb(r: u8, g: u8, b: u8) -> u32 {
    (0xffu32 << 24) | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32)
}

pub fn rgb_from_argb(argb: u32) -> (u8, u8, u8) {
    (((argb >> 16) & 255) as u8, ((argb >> 8) & 255) as u8, (argb & 255) as u8)
}

pub fn argb_from_hex(hex: &str) -> Option<u32> {
    let h = hex.trim().trim_start_matches('#');
    if !h.is_ascii() {
        return None;
    }
    match h.len() {
        3 => {
            let r = u8::from_str_radix(&h[0..1], 16).ok()? * 17;
            let g = u8::from_str_radix(&h[1..2], 16).ok()? * 17;
            let b = u8::from_str_radix(&h[2..3], 16).ok()? * 17;
            Some(argb_from_rgb(r, g, b))
        }
        6 => {
            let r = u8::from_str_radix(&h[0..2], 16).ok()?;
            let g = u8::from_str_radix(&h[2..4], 16).ok()?;
            let b = u8::from_str_radix(&h[4..6], 16).ok()?;
            Some(argb_from_rgb(r, g, b))
        }
        8 => {
            let r = u8::from_str_radix(&h[2..4], 16).ok()?;
            let g = u8::from_str_radix(&h[4..6], 16).ok()?;
            let b = u8::from_str_radix(&h[6..8], 16).ok()?;
            Some(argb_from_rgb(r, g, b))
        }
        _ => None,
    }
}

fn linearized(channel: u8) -> f64 {
    let n = channel as f64 / 255.0;
    if n <= 0.040449936 { n / 12.92 * 100.0 } else { ((n + 0.055) / 1.055).powf(2.4) * 100.0 }
}

fn delinearized(channel: f64) -> u8 {
    let n = channel / 100.0;
    let d = if n <= 0.0031308 { n * 12.92 } else { 1.055 * n.powf(1.0 / 2.4) - 0.055 };
    (d * 255.0).round().clamp(0.0, 255.0) as u8
}

fn argb_from_linrgb(linrgb: [f64; 3]) -> u32 {
    argb_from_rgb(delinearized(linrgb[0]), delinearized(linrgb[1]), delinearized(linrgb[2]))
}

fn lab_f(t: f64) -> f64 {
    let e = 0.008856451679035631;
    let kappa = 24389.0 / 27.0;
    if t > e { t.powf(1.0 / 3.0) } else { (kappa * t + 16.0) / 116.0 }
}

fn lab_invf(ft: f64) -> f64 {
    let e = 0.008856451679035631;
    let kappa = 24389.0 / 27.0;
    let ft3 = ft * ft * ft;
    if ft3 > e { ft3 } else { (116.0 * ft - 16.0) / kappa }
}

fn y_from_lstar(lstar: f64) -> f64 {
    100.0 * lab_invf((lstar + 16.0) / 116.0)
}

fn lstar_from_y(y: f64) -> f64 {
    lab_f(y / 100.0) * 116.0 - 16.0
}

fn argb_from_lstar(lstar: f64) -> u32 {
    let y = y_from_lstar(lstar);
    let c = delinearized(y);
    argb_from_rgb(c, c, c)
}

#[derive(Clone, Copy, Debug)]
struct ViewingConditions {
    n: f64,
    aw: f64,
    nbb: f64,
    ncb: f64,
    c: f64,
    nc: f64,
    rgb_d: [f64; 3],
    fl: f64,
    z: f64,
}

static DEFAULT_SRGB_VC: LazyLock<ViewingConditions> = LazyLock::new(ViewingConditions::compute_default_srgb);

impl ViewingConditions {
    fn default_srgb() -> &'static Self {
        &DEFAULT_SRGB_VC
    }

    fn compute_default_srgb() -> Self {
        let wp = WHITE_POINT_D65;
        let adapting_lum = (200.0 / PI) * y_from_lstar(50.0) / 100.0;
        let background_lstar = 50.0;
        let surround = 2.0;

        let r_w = wp[0] * 0.401288 + wp[1] * 0.650173 + wp[2] * -0.051461;
        let g_w = wp[0] * -0.250268 + wp[1] * 1.204414 + wp[2] * 0.045854;
        let b_w = wp[0] * -0.002079 + wp[1] * 0.048952 + wp[2] * 0.953127;

        let f = 0.8 + surround / 10.0;
        let c = if f >= 0.9 { lerp(0.59, 0.69, (f - 0.9) * 10.0) } else { lerp(0.525, 0.59, (f - 0.8) * 10.0) };
        let d = (f * (1.0 - (1.0 / 3.6) * ((-adapting_lum - 42.0) / 92.0).exp())).clamp(0.0, 1.0);
        let nc = f;
        let rgb_d = [d * (100.0 / r_w) + 1.0 - d, d * (100.0 / g_w) + 1.0 - d, d * (100.0 / b_w) + 1.0 - d];

        let k = 1.0 / (5.0 * adapting_lum + 1.0);
        let k4 = k * k * k * k;
        let k4f = 1.0 - k4;
        let fl = k4 * adapting_lum + 0.1 * k4f * k4f * (5.0 * adapting_lum).cbrt();
        let n = y_from_lstar(background_lstar) / wp[1];
        let z = 1.48 + n.sqrt();
        let nbb = 0.725 / n.powf(0.2);
        let ncb = nbb;

        let rgb_af = [
            (fl * rgb_d[0] * r_w / 100.0).powf(0.42),
            (fl * rgb_d[1] * g_w / 100.0).powf(0.42),
            (fl * rgb_d[2] * b_w / 100.0).powf(0.42),
        ];
        let rgb_a = [
            400.0 * rgb_af[0] / (rgb_af[0] + 27.13),
            400.0 * rgb_af[1] / (rgb_af[1] + 27.13),
            400.0 * rgb_af[2] / (rgb_af[2] + 27.13),
        ];
        let aw = (2.0 * rgb_a[0] + rgb_a[1] + 0.05 * rgb_a[2]) * nbb;

        Self { n, aw, nbb, ncb, c, nc, rgb_d, fl, z }
    }
}

fn cam16_hue_from_int(argb: u32) -> f64 {
    let vc = ViewingConditions::default_srgb();
    let (r, g, b) = rgb_from_argb(argb);
    let rl = linearized(r);
    let gl = linearized(g);
    let bl = linearized(b);

    let x = 0.41233895 * rl + 0.35762064 * gl + 0.18051042 * bl;
    let y = 0.2126 * rl + 0.7152 * gl + 0.0722 * bl;
    let z = 0.01932141 * rl + 0.11916382 * gl + 0.95034478 * bl;

    let r_c = 0.401288 * x + 0.650173 * y - 0.051461 * z;
    let g_c = -0.250268 * x + 1.204414 * y + 0.045854 * z;
    let b_c = -0.002079 * x + 0.048952 * y + 0.953127 * z;

    let r_d = vc.rgb_d[0] * r_c;
    let g_d = vc.rgb_d[1] * g_c;
    let b_d = vc.rgb_d[2] * b_c;

    let r_af = (vc.fl * r_d.abs() / 100.0).powf(0.42);
    let g_af = (vc.fl * g_d.abs() / 100.0).powf(0.42);
    let b_af = (vc.fl * b_d.abs() / 100.0).powf(0.42);

    let r_a = signum(r_d) * 400.0 * r_af / (r_af + 27.13);
    let g_a = signum(g_d) * 400.0 * g_af / (g_af + 27.13);
    let b_a = signum(b_d) * 400.0 * b_af / (b_af + 27.13);

    let a = (11.0 * r_a + -12.0 * g_a + b_a) / 11.0;
    let bb = (r_a + g_a - 2.0 * b_a) / 9.0;
    sanitize_degrees(bb.atan2(a) * 180.0 / PI)
}

struct HctSolver;

impl HctSolver {
    fn sanitize_radians(angle: f64) -> f64 {
        (angle + PI * 8.0) % (PI * 2.0)
    }

    fn true_delinearized(rgb_component: f64) -> f64 {
        let n = rgb_component / 100.0;
        let d = if n <= 0.0031308 { n * 12.92 } else { 1.055 * n.powf(1.0 / 2.4) - 0.055 };
        d * 255.0
    }

    fn chromatic_adaptation(component: f64) -> f64 {
        let af = component.abs().powf(0.42);
        signum(component) * 400.0 * af / (af + 27.13)
    }

    fn inverse_chromatic_adaptation(adapted: f64) -> f64 {
        let abs = adapted.abs();
        let base = (27.13 * abs / (400.0 - abs)).max(0.0);
        signum(adapted) * base.powf(1.0 / 0.42)
    }

    fn hue_of(linrgb: [f64; 3]) -> f64 {
        let sd = matrix_multiply(linrgb, SCALED_DISCOUNT_FROM_LINRGB);
        let r_a = Self::chromatic_adaptation(sd[0]);
        let g_a = Self::chromatic_adaptation(sd[1]);
        let b_a = Self::chromatic_adaptation(sd[2]);
        let a = (11.0 * r_a + -12.0 * g_a + b_a) / 11.0;
        let b = (r_a + g_a - 2.0 * b_a) / 9.0;
        b.atan2(a)
    }

    fn are_in_cyclic_order(a: f64, b: f64, c: f64) -> bool {
        Self::sanitize_radians(b - a) < Self::sanitize_radians(c - a)
    }

    fn intercept(source: f64, mid: f64, target: f64) -> f64 {
        (mid - source) / (target - source)
    }

    fn lerp_point(source: [f64; 3], t: f64, target: [f64; 3]) -> [f64; 3] {
        [
            source[0] + (target[0] - source[0]) * t,
            source[1] + (target[1] - source[1]) * t,
            source[2] + (target[2] - source[2]) * t,
        ]
    }

    fn set_coordinate(source: [f64; 3], coordinate: f64, target: [f64; 3], axis: usize) -> [f64; 3] {
        let t = Self::intercept(source[axis], coordinate, target[axis]);
        Self::lerp_point(source, t, target)
    }

    fn is_bounded(x: f64) -> bool {
        (0.0..=100.0).contains(&x)
    }

    fn nth_vertex(y: f64, n: usize) -> [f64; 3] {
        let k_r = Y_FROM_LINRGB[0];
        let k_g = Y_FROM_LINRGB[1];
        let k_b = Y_FROM_LINRGB[2];
        let coord_a = if n % 4 <= 1 { 0.0 } else { 100.0 };
        let coord_b = if n.is_multiple_of(2) { 0.0 } else { 100.0 };
        if n < 4 {
            let g = coord_a;
            let b = coord_b;
            let r = (y - g * k_g - b * k_b) / k_r;
            if Self::is_bounded(r) { [r, g, b] } else { [-1.0, -1.0, -1.0] }
        } else if n < 8 {
            let b = coord_a;
            let r = coord_b;
            let g = (y - r * k_r - b * k_b) / k_g;
            if Self::is_bounded(g) { [r, g, b] } else { [-1.0, -1.0, -1.0] }
        } else {
            let r = coord_a;
            let g = coord_b;
            let b = (y - r * k_r - g * k_g) / k_b;
            if Self::is_bounded(b) { [r, g, b] } else { [-1.0, -1.0, -1.0] }
        }
    }

    fn bisect_to_segment(y: f64, target_hue: f64) -> ([f64; 3], [f64; 3]) {
        let mut left = [-1.0, -1.0, -1.0];
        let mut right = left;
        let mut left_hue = 0.0;
        let mut right_hue = 0.0;
        let mut initialized = false;
        let mut uncut = true;
        for n in 0..12 {
            let mid = Self::nth_vertex(y, n);
            if mid[0] < 0.0 {
                continue;
            }
            let mid_hue = Self::hue_of(mid);
            if !initialized {
                left = mid;
                right = mid;
                left_hue = mid_hue;
                right_hue = mid_hue;
                initialized = true;
                continue;
            }
            if uncut || Self::are_in_cyclic_order(left_hue, mid_hue, right_hue) {
                uncut = false;
                if Self::are_in_cyclic_order(left_hue, target_hue, mid_hue) {
                    right = mid;
                    right_hue = mid_hue;
                } else {
                    left = mid;
                    left_hue = mid_hue;
                }
            }
        }
        (left, right)
    }

    fn midpoint(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
        [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0, (a[2] + b[2]) / 2.0]
    }

    fn critical_plane_below(x: f64) -> i32 {
        (x - 0.5).floor() as i32
    }

    fn critical_plane_above(x: f64) -> i32 {
        (x - 0.5).ceil() as i32
    }

    fn bisect_to_limit(y: f64, target_hue: f64) -> [f64; 3] {
        let (mut left, mut right) = Self::bisect_to_segment(y, target_hue);
        let mut left_hue = Self::hue_of(left);
        for axis in 0..3 {
            if left[axis] != right[axis] {
                let (mut l_plane, mut r_plane) = if left[axis] < right[axis] {
                    (
                        Self::critical_plane_below(Self::true_delinearized(left[axis])),
                        Self::critical_plane_above(Self::true_delinearized(right[axis])),
                    )
                } else {
                    (
                        Self::critical_plane_above(Self::true_delinearized(left[axis])),
                        Self::critical_plane_below(Self::true_delinearized(right[axis])),
                    )
                };
                for _ in 0..8 {
                    if (r_plane - l_plane).abs() <= 1 {
                        break;
                    }
                    let m_plane = ((l_plane + r_plane) as f64 / 2.0).floor() as i32;
                    let mid_plane_coord = CRITICAL_PLANES[m_plane as usize];
                    let mid = Self::set_coordinate(left, mid_plane_coord, right, axis);
                    let mid_hue = Self::hue_of(mid);
                    if Self::are_in_cyclic_order(left_hue, target_hue, mid_hue) {
                        right = mid;
                        r_plane = m_plane;
                    } else {
                        left = mid;
                        left_hue = mid_hue;
                        l_plane = m_plane;
                    }
                }
            }
        }
        Self::midpoint(left, right)
    }

    fn find_result_by_j(hue_radians: f64, chroma: f64, y: f64) -> u32 {
        let mut j = y.sqrt() * 11.0;
        let vc = ViewingConditions::default_srgb();
        let t_inner_coeff = 1.0 / (1.64 - 0.29_f64.powf(vc.n)).powf(0.73);
        let e_hue = 0.25 * ((hue_radians + 2.0).cos() + 3.8);
        let p1 = e_hue * (50000.0 / 13.0) * vc.nc * vc.ncb;
        let h_sin = hue_radians.sin();
        let h_cos = hue_radians.cos();

        for iteration in 0..5 {
            let j_norm = j / 100.0;
            let alpha = if chroma == 0.0 || j == 0.0 { 0.0 } else { chroma / j_norm.sqrt() };
            let t = (alpha * t_inner_coeff).powf(1.0 / 0.9);
            let ac = vc.aw * j_norm.powf(1.0 / vc.c / vc.z);
            let p2 = ac / vc.nbb;
            let gamma = 23.0 * (p2 + 0.305) * t / (23.0 * p1 + 11.0 * t * h_cos + 108.0 * t * h_sin);
            let a = gamma * h_cos;
            let b = gamma * h_sin;
            let r_a = (460.0 * p2 + 451.0 * a + 288.0 * b) / 1403.0;
            let g_a = (460.0 * p2 - 891.0 * a - 261.0 * b) / 1403.0;
            let b_a = (460.0 * p2 - 220.0 * a - 6300.0 * b) / 1403.0;
            let r_cs = Self::inverse_chromatic_adaptation(r_a);
            let g_cs = Self::inverse_chromatic_adaptation(g_a);
            let b_cs = Self::inverse_chromatic_adaptation(b_a);
            let linrgb = matrix_multiply([r_cs, g_cs, b_cs], LINRGB_FROM_SCALED_DISCOUNT);
            if linrgb[0] < 0.0 || linrgb[1] < 0.0 || linrgb[2] < 0.0 {
                return 0;
            }
            let fn_j = Y_FROM_LINRGB[0] * linrgb[0] + Y_FROM_LINRGB[1] * linrgb[1] + Y_FROM_LINRGB[2] * linrgb[2];
            if fn_j <= 0.0 {
                return 0;
            }
            if iteration == 4 || (fn_j - y).abs() < 0.002 {
                if linrgb[0] > 100.01 || linrgb[1] > 100.01 || linrgb[2] > 100.01 {
                    return 0;
                }
                return argb_from_linrgb(linrgb);
            }
            j -= (fn_j - y) * j / (2.0 * fn_j);
        }
        0
    }

    fn solve_to_int(hue_degrees: f64, chroma: f64, lstar: f64) -> u32 {
        if chroma < 0.0001 || !(0.0001..=99.9999).contains(&lstar) {
            return argb_from_lstar(lstar);
        }
        let hue = sanitize_degrees(hue_degrees);
        let hue_radians = hue / 180.0 * PI;
        let y = y_from_lstar(lstar);
        let exact = Self::find_result_by_j(hue_radians, chroma, y);
        if exact != 0 {
            return exact;
        }
        let linrgb = Self::bisect_to_limit(y, hue_radians);
        argb_from_linrgb(linrgb)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Hct {
    pub hue: f64,
}

impl Hct {
    pub fn from_int(argb: u32) -> Self {
        Self { hue: cam16_hue_from_int(argb) }
    }

    fn is_yellow(hue: f64) -> bool {
        (105.0..125.0).contains(&hue)
    }
}

#[derive(Clone, Copy, Debug)]
struct TonalPalette {
    hue: f64,
    chroma: f64,
}

impl TonalPalette {
    fn from_hue_and_chroma(hue: f64, chroma: f64) -> Self {
        Self { hue, chroma }
    }

    fn tone(self, tone: f64) -> u32 {
        if tone == 99.0 && Hct::is_yellow(self.hue) {
            return average_argb(self.tone(98.0), self.tone(100.0));
        }
        HctSolver::solve_to_int(self.hue, self.chroma, tone)
    }
}

fn average_argb(a: u32, b: u32) -> u32 {
    let (r1, g1, b1) = rgb_from_argb(a);
    let (r2, g2, b2) = rgb_from_argb(b);
    let r = ((r1 as f64 + r2 as f64) / 2.0).round() as u8;
    let g = ((g1 as f64 + g2 as f64) / 2.0).round() as u8;
    let bl = ((b1 as f64 + b2 as f64) / 2.0).round() as u8;
    argb_from_rgb(r, g, bl)
}

#[derive(Clone, Copy, Debug)]
struct ContrastCurve {
    low: f64,
    normal: f64,
    medium: f64,
    high: f64,
}

impl ContrastCurve {
    const fn new(low: f64, normal: f64, medium: f64, high: f64) -> Self {
        Self { low, normal, medium, high }
    }

    fn get(self, contrast_level: f64) -> f64 {
        if contrast_level <= -1.0 {
            self.low
        } else if contrast_level < 0.0 {
            lerp(self.low, self.normal, contrast_level + 1.0)
        } else if contrast_level < 0.5 {
            lerp(self.normal, self.medium, contrast_level / 0.5)
        } else if contrast_level < 1.0 {
            lerp(self.medium, self.high, (contrast_level - 0.5) / 0.5)
        } else {
            self.high
        }
    }
}

struct Contrast;

impl Contrast {
    fn ratio_of_tones(t1: f64, t2: f64) -> f64 {
        Self::ratio_of_ys(y_from_lstar(t1.clamp(0.0, 100.0)), y_from_lstar(t2.clamp(0.0, 100.0)))
    }

    fn ratio_of_ys(y1: f64, y2: f64) -> f64 {
        let lighter = y1.max(y2);
        let darker = if lighter == y2 { y1 } else { y2 };
        (lighter + 5.0) / (darker + 5.0)
    }

    fn lighter(tone: f64, ratio: f64) -> f64 {
        if !(0.0..=100.0).contains(&tone) {
            return -1.0;
        }
        let dark_y = y_from_lstar(tone);
        let light_y = ratio * (dark_y + 5.0) - 5.0;
        let real_contrast = Self::ratio_of_ys(light_y, dark_y);
        let delta = (real_contrast - ratio).abs();
        if real_contrast < ratio && delta > 0.04 {
            return -1.0;
        }
        let ret = lstar_from_y(light_y) + 0.4;
        if !(0.0..=100.0).contains(&ret) { -1.0 } else { ret }
    }

    fn darker(tone: f64, ratio: f64) -> f64 {
        if !(0.0..=100.0).contains(&tone) {
            return -1.0;
        }
        let light_y = y_from_lstar(tone);
        let dark_y = (light_y + 5.0) / ratio - 5.0;
        let real_contrast = Self::ratio_of_ys(light_y, dark_y);
        let delta = (real_contrast - ratio).abs();
        if real_contrast < ratio && delta > 0.04 {
            return -1.0;
        }
        let ret = lstar_from_y(dark_y) - 0.4;
        if !(0.0..=100.0).contains(&ret) { -1.0 } else { ret }
    }

    fn lighter_unsafe(tone: f64, ratio: f64) -> f64 {
        let l = Self::lighter(tone, ratio);
        if l < 0.0 { 100.0 } else { l }
    }

    fn darker_unsafe(tone: f64, ratio: f64) -> f64 {
        let d = Self::darker(tone, ratio);
        if d < 0.0 { 0.0 } else { d }
    }
}

fn tone_prefers_light_foreground(tone: f64) -> bool {
    tone.round() < 60.0
}

fn foreground_tone(bg_tone: f64, ratio: f64) -> f64 {
    let lighter = Contrast::lighter_unsafe(bg_tone, ratio);
    let darker = Contrast::darker_unsafe(bg_tone, ratio);
    let lighter_ratio = Contrast::ratio_of_tones(lighter, bg_tone);
    let darker_ratio = Contrast::ratio_of_tones(darker, bg_tone);
    if tone_prefers_light_foreground(bg_tone) {
        let negligible = (lighter_ratio - darker_ratio).abs() < 0.1 && lighter_ratio < ratio && darker_ratio < ratio;
        if lighter_ratio >= ratio || lighter_ratio >= darker_ratio || negligible { lighter } else { darker }
    } else if darker_ratio >= ratio || darker_ratio >= lighter_ratio {
        darker
    } else {
        lighter
    }
}

/// Evaluates a single DynamicColor role against its background (2021 spec, no toneDeltaPair).
fn resolve_single_tone(initial_tone: f64, bg_tone: f64, curve: ContrastCurve, contrast_level: f64) -> f64 {
    let mut answer = initial_tone;
    let desired = curve.get(contrast_level);
    if Contrast::ratio_of_tones(bg_tone, answer) < desired || contrast_level < 0.0 {
        answer = foreground_tone(bg_tone, desired);
    }
    answer
}

#[derive(Clone, Copy, Debug)]
struct ToneRole {
    initial: f64,
    curve: ContrastCurve,
}

/// Evaluates a paired (container, accent) ToneDeltaPair with polarity = "nearer", stayTogether = false (2021 spec).
fn resolve_nearer_pair(
    is_dark: bool,
    contrast_level: f64,
    bg_tone: f64,
    nearer: ToneRole,
    farther: ToneRole,
    delta: f64,
) -> (f64, f64) {
    let decrease = contrast_level < 0.0;
    let expansion_dir = if is_dark { 1.0 } else { -1.0 };

    let mut n_tone = nearer.initial;
    let mut f_tone = farther.initial;

    let n_contrast = nearer.curve.get(contrast_level);
    let f_contrast = farther.curve.get(contrast_level);
    if Contrast::ratio_of_tones(bg_tone, n_tone) < n_contrast {
        n_tone = foreground_tone(bg_tone, n_contrast);
    }
    if Contrast::ratio_of_tones(bg_tone, f_tone) < f_contrast {
        f_tone = foreground_tone(bg_tone, f_contrast);
    }
    if decrease {
        n_tone = foreground_tone(bg_tone, n_contrast);
        f_tone = foreground_tone(bg_tone, f_contrast);
    }

    if (f_tone - n_tone) * expansion_dir < delta {
        f_tone = (n_tone + delta * expansion_dir).clamp(0.0, 100.0);
        if (f_tone - n_tone) * expansion_dir < delta {
            n_tone = (f_tone - delta * expansion_dir).clamp(0.0, 100.0);
        }
    }

    if (50.0..60.0).contains(&n_tone) {
        if expansion_dir > 0.0 {
            n_tone = 60.0;
            f_tone = f_tone.max(n_tone + delta * expansion_dir);
        } else {
            n_tone = 49.0;
            f_tone = f_tone.min(n_tone + delta * expansion_dir);
        }
    } else if (50.0..60.0).contains(&f_tone) {
        f_tone = if expansion_dir > 0.0 { 60.0 } else { 49.0 };
    }

    (n_tone, f_tone)
}

/// Material 3 SchemeTonalSpot (2021 spec, matching `new SchemeTonalSpot(Hct.fromInt(seed), isDark, 0)` in web/mcu.js).
#[derive(Clone, Copy, Debug)]
pub struct SchemeTonalSpot {
    is_dark: bool,
    contrast_level: f64,
    highest_surface: f64,
    accent_pair: (f64, f64),
    primary_palette: TonalPalette,
    secondary_palette: TonalPalette,
    neutral_palette: TonalPalette,
    neutral_variant_palette: TonalPalette,
    error_palette: TonalPalette,
}

impl SchemeTonalSpot {
    pub fn new(source: Hct, is_dark: bool, contrast_level: f64) -> Self {
        let highest_surface = if is_dark {
            ContrastCurve::new(24.0, 24.0, 29.0, 34.0).get(contrast_level)
        } else {
            ContrastCurve::new(87.0, 87.0, 80.0, 75.0).get(contrast_level)
        };
        let accent_pair = resolve_nearer_pair(
            is_dark,
            contrast_level,
            highest_surface,
            ToneRole { initial: if is_dark { 30.0 } else { 90.0 }, curve: ContrastCurve::new(1.0, 1.0, 3.0, 4.5) },
            ToneRole { initial: if is_dark { 80.0 } else { 40.0 }, curve: ContrastCurve::new(3.0, 4.5, 7.0, 7.0) },
            10.0,
        );
        Self {
            is_dark,
            contrast_level,
            highest_surface,
            accent_pair,
            primary_palette: TonalPalette::from_hue_and_chroma(source.hue, 36.0),
            secondary_palette: TonalPalette::from_hue_and_chroma(source.hue, 16.0),
            neutral_palette: TonalPalette::from_hue_and_chroma(source.hue, 6.0),
            neutral_variant_palette: TonalPalette::from_hue_and_chroma(source.hue, 8.0),
            error_palette: TonalPalette::from_hue_and_chroma(25.0, 84.0),
        }
    }

    fn inverse_surface_tone(&self) -> f64 {
        if self.is_dark { 90.0 } else { 20.0 }
    }

    pub fn surface(&self) -> u32 {
        self.neutral_palette.tone(if self.is_dark { 6.0 } else { 98.0 })
    }

    pub fn surface_container_lowest(&self) -> u32 {
        let t = if self.is_dark { ContrastCurve::new(4.0, 4.0, 2.0, 0.0).get(self.contrast_level) } else { 100.0 };
        self.neutral_palette.tone(t)
    }

    pub fn surface_container(&self) -> u32 {
        let t = if self.is_dark {
            ContrastCurve::new(12.0, 12.0, 16.0, 20.0).get(self.contrast_level)
        } else {
            ContrastCurve::new(94.0, 94.0, 92.0, 90.0).get(self.contrast_level)
        };
        self.neutral_palette.tone(t)
    }

    pub fn surface_container_high(&self) -> u32 {
        let t = if self.is_dark {
            ContrastCurve::new(17.0, 17.0, 21.0, 25.0).get(self.contrast_level)
        } else {
            ContrastCurve::new(92.0, 92.0, 88.0, 85.0).get(self.contrast_level)
        };
        self.neutral_palette.tone(t)
    }

    pub fn surface_container_highest(&self) -> u32 {
        let t = if self.is_dark {
            ContrastCurve::new(22.0, 22.0, 26.0, 30.0).get(self.contrast_level)
        } else {
            ContrastCurve::new(90.0, 90.0, 84.0, 80.0).get(self.contrast_level)
        };
        self.neutral_palette.tone(t)
    }

    pub fn on_surface(&self) -> u32 {
        let t = resolve_single_tone(
            if self.is_dark { 90.0 } else { 10.0 },
            self.highest_surface,
            ContrastCurve::new(4.5, 7.0, 11.0, 21.0),
            self.contrast_level,
        );
        self.neutral_palette.tone(t)
    }

    pub fn on_surface_variant(&self) -> u32 {
        let t = resolve_single_tone(
            if self.is_dark { 80.0 } else { 30.0 },
            self.highest_surface,
            ContrastCurve::new(3.0, 4.5, 7.0, 11.0),
            self.contrast_level,
        );
        self.neutral_variant_palette.tone(t)
    }

    pub fn outline(&self) -> u32 {
        let t = resolve_single_tone(
            if self.is_dark { 60.0 } else { 50.0 },
            self.highest_surface,
            ContrastCurve::new(1.5, 3.0, 4.5, 7.0),
            self.contrast_level,
        );
        self.neutral_variant_palette.tone(t)
    }

    pub fn primary(&self) -> u32 {
        self.primary_palette.tone(self.accent_pair.1)
    }

    pub fn on_primary(&self) -> u32 {
        let t = resolve_single_tone(
            if self.is_dark { 20.0 } else { 100.0 },
            self.accent_pair.1,
            ContrastCurve::new(4.5, 7.0, 11.0, 21.0),
            self.contrast_level,
        );
        self.primary_palette.tone(t)
    }

    pub fn primary_container(&self) -> u32 {
        self.primary_palette.tone(self.accent_pair.0)
    }

    pub fn on_primary_container(&self) -> u32 {
        let t = resolve_single_tone(
            if self.is_dark { 90.0 } else { 30.0 },
            self.accent_pair.0,
            ContrastCurve::new(3.0, 4.5, 7.0, 11.0),
            self.contrast_level,
        );
        self.primary_palette.tone(t)
    }

    pub fn inverse_primary(&self) -> u32 {
        let t = resolve_single_tone(
            if self.is_dark { 40.0 } else { 80.0 },
            self.inverse_surface_tone(),
            ContrastCurve::new(3.0, 4.5, 7.0, 7.0),
            self.contrast_level,
        );
        self.primary_palette.tone(t)
    }

    pub fn secondary_container(&self) -> u32 {
        self.secondary_palette.tone(self.accent_pair.0)
    }

    pub fn on_secondary_container(&self) -> u32 {
        let t = resolve_single_tone(
            if self.is_dark { 90.0 } else { 30.0 },
            self.accent_pair.0,
            ContrastCurve::new(3.0, 4.5, 7.0, 11.0),
            self.contrast_level,
        );
        self.secondary_palette.tone(t)
    }

    pub fn error(&self) -> u32 {
        self.error_palette.tone(self.accent_pair.1)
    }

    pub fn on_error(&self) -> u32 {
        let t = resolve_single_tone(
            if self.is_dark { 20.0 } else { 100.0 },
            self.accent_pair.1,
            ContrastCurve::new(4.5, 7.0, 11.0, 21.0),
            self.contrast_level,
        );
        self.error_palette.tone(t)
    }

    pub fn error_container(&self) -> u32 {
        self.error_palette.tone(self.accent_pair.0)
    }

    pub fn on_error_container(&self) -> u32 {
        let t = resolve_single_tone(
            if self.is_dark { 90.0 } else { 30.0 },
            self.accent_pair.0,
            ContrastCurve::new(3.0, 4.5, 7.0, 11.0),
            self.contrast_level,
        );
        self.error_palette.tone(t)
    }
}
