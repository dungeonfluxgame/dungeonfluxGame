//! The phone join QR code as a picture the page's content security policy allows: an `img` whose
//! source is an SVG `data:` URL (the policy has `img-src 'self' data:` and no inline style). The
//! server makes the modules; this only draws them, with the four light modules around the code
//! that a camera needs to find it.

use crate::wire_campaign::QrModules;

/// The light modules around the code on every side.
const QUIET_MODULES: usize = 4;

/// `data:image/svg+xml,` and the percent-encoded SVG of `modules`: a white square and one black
/// path of per-row runs. `None` when the modules are not a valid square, so nothing is drawn.
pub fn qr_svg_data_url(modules: &QrModules) -> Option<String> {
    if !modules.is_valid() {
        return None;
    }
    let width = usize::from(modules.width);
    let size = width + 2 * QUIET_MODULES;
    let mut path = String::new();
    let cells: Vec<bool> = modules.dark.bytes().map(|module| module == b'1').collect();
    for row in 0..width {
        let mut column = 0;
        while column < width {
            if !cells[row * width + column] {
                column += 1;
                continue;
            }
            let start = column;
            while column < width && cells[row * width + column] {
                column += 1;
            }
            let run = column - start;
            path.push_str(&format!(
                "M{} {}h{run}v1h-{run}z",
                start + QUIET_MODULES,
                row + QUIET_MODULES
            ));
        }
    }
    let svg = format!(
        "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 {size} {size}' \
         shape-rendering='crispEdges'><rect width='{size}' height='{size}' fill='#fff'/>\
         <path d='{path}' fill='#000'/></svg>"
    );
    Some(format!("data:image/svg+xml,{}", percent_encode(&svg)))
}

/// Every byte but a letter, a digit and `-_.~` as `%XX`.
fn percent_encode(text: &str) -> String {
    let mut encoded = String::with_capacity(text.len() * 2);
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(url: &str) -> String {
        let body = url.strip_prefix("data:image/svg+xml,").expect("a data URL");
        let bytes = body.as_bytes();
        let mut out = Vec::new();
        let mut index = 0;
        while index < bytes.len() {
            if bytes[index] == b'%' {
                let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).unwrap();
                out.push(u8::from_str_radix(hex, 16).unwrap());
                index += 3;
            } else {
                out.push(bytes[index]);
                index += 1;
            }
        }
        String::from_utf8(out).unwrap()
    }

    /// The grid the SVG's path paints, quiet zone included.
    fn grid_of(svg: &str, size: usize) -> Vec<Vec<bool>> {
        let path = svg
            .split("<path d='")
            .nth(1)
            .unwrap()
            .split('\'')
            .next()
            .unwrap();
        let mut grid = vec![vec![false; size]; size];
        for run in path.split('M').filter(|run| !run.is_empty()) {
            let (x, rest) = run.split_once(' ').unwrap();
            let (y, rest) = rest.split_once('h').unwrap();
            let (len, _) = rest.split_once('v').unwrap();
            let (x, y, len): (usize, usize, usize) =
                (x.parse().unwrap(), y.parse().unwrap(), len.parse().unwrap());
            for cell in &mut grid[y][x..x + len] {
                *cell = true;
            }
        }
        grid
    }

    fn modules(text: &str) -> QrModules {
        df_qr::qr_modules(text).expect("the text fits a QR code")
    }

    #[test]
    fn the_path_paints_the_modules_inside_a_four_module_quiet_zone() {
        let qr = modules("https://abc.tables.example/play?k=abc");
        let url = qr_svg_data_url(&qr).unwrap();
        let svg = decode(&url);
        let size = usize::from(qr.width) + 2 * QUIET_MODULES;
        assert!(svg.contains(&format!("viewBox='0 0 {size} {size}'")));
        assert!(svg.contains("shape-rendering='crispEdges'"));
        let grid = grid_of(&svg, size);
        for (row, cells) in grid.iter().enumerate() {
            for (column, painted) in cells.iter().enumerate() {
                let inside = (QUIET_MODULES..size - QUIET_MODULES).contains(&row)
                    && (QUIET_MODULES..size - QUIET_MODULES).contains(&column);
                let expected = inside
                    && qr.dark.as_bytes()
                        [(row - QUIET_MODULES) * usize::from(qr.width) + column - QUIET_MODULES]
                        == b'1';
                assert_eq!(*painted, expected, "{row},{column}");
            }
        }
    }

    #[test]
    fn the_picture_decodes_to_the_signed_link_it_was_made_from() {
        let link = format!(
            "https://0123456789abcdef0123456789abcdef.tables.example/play?k={}&code=ABC234",
            "Zk3_".repeat(25)
        );
        assert!(link.len() > 130, "{}", link.len());
        let qr = modules(&link);
        let svg = decode(&qr_svg_data_url(&qr).unwrap());
        let size = usize::from(qr.width) + 2 * QUIET_MODULES;
        let grid = grid_of(&svg, size);
        let scale = 6;
        let side = size * scale;
        let mut image = rqrr::PreparedImage::prepare_from_greyscale(side, side, |x, y| {
            if grid[y / scale][x / scale] { 0 } else { 255 }
        });
        let grids = image.detect_grids();
        assert_eq!(grids.len(), 1, "one code is found");
        let (_, decoded) = grids[0].decode().expect("the code decodes");
        assert_eq!(decoded, link);
    }

    #[test]
    fn an_invalid_matrix_draws_nothing() {
        let wrong = QrModules {
            width: 3,
            dark: "10".to_owned(),
        };
        assert_eq!(qr_svg_data_url(&wrong), None);
    }

    #[test]
    fn the_data_url_has_no_character_a_url_or_an_attribute_could_trip_on() {
        let url = qr_svg_data_url(&modules("https://a.example/play?k=a")).unwrap();
        let body = url.strip_prefix("data:image/svg+xml,").unwrap();
        assert!(
            body.bytes().all(|byte| byte.is_ascii_alphanumeric()
                || matches!(byte, b'-' | b'_' | b'.' | b'~' | b'%'))
        );
    }
}
