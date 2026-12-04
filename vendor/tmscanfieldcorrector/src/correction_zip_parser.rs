// Copyright (c) 2026 Trusted Metal. All Rights Reserved.
//
// This source code is licensed under a proprietary Consortium Shared-Source License.
//
// RESTRICTED ACCESS: Use, modification, and redistribution of this code are strictly
// limited to active corporate members of America Makes in good standing.
// Redistribution to the general public or non-members is strictly prohibited.
// Redistribution of any Generated Artifacts or outputs outside your organization is forbidden.
//
// See the accompanying LICENSE file for the full terms of this agreement.

use crate::float_trait::{Float, ValidRangeDim};
use crate::grid::{Grid, Limits};
use crate::sfcorr::{GalvoCharacteristics, MmFrame, ScanFieldCorrector};
use crate::LOOKUPDIM;
use serde::Deserialize;
use std::io::Read;

#[derive(Deserialize)]
struct GalvoGrid(f64, f64, usize);

#[derive(Deserialize)]
#[allow(dead_code)]
struct Manifest {
    x_galvo_grid: GalvoGrid,
    y_galvo_grid: GalvoGrid,
    #[serde(default)]
    z_galvo_grid: Option<GalvoGrid>,
    x_galvo_file: String,
    y_galvo_file: String,
    #[serde(default)]
    z_galvo_file: Option<String>,
    #[serde(default)]
    mm_frame: Option<String>,
}

/// Parse a whitespace-delimited text matrix of floats.
fn parse_text_matrix<T: Float>(contents: &str, rows: usize, cols: usize) -> Result<Vec<Vec<T>>, String> {
    let mut mat = Vec::with_capacity(rows);
    for (row_idx, line) in contents.lines().enumerate() {
        if row_idx >= rows {
            break;
        }
        let row_vals: Result<Vec<T>, _> = line
            .split_whitespace()
            .take(cols)
            .map(|s| {
                s.parse::<f64>()
                    .map(T::from_f64)
                    .map_err(|e| format!("Parse error row {row_idx}: {e}"))
            })
            .collect();
        let row_vals = row_vals?;
        if row_vals.len() < cols {
            return Err(format!(
                "Insufficient data in row {row_idx}: expected {cols}, got {}",
                row_vals.len()
            ));
        }
        mat.push(row_vals);
    }
    if mat.len() != rows {
        return Err(format!("Expected {rows} rows but found {}", mat.len()));
    }
    Ok(mat)
}

/// Load a `ScanFieldCorrector` from a correction ZIP archive.
///
/// Mirrors C++ `CorrectionZipParser<T, RD>::loadAllData`.
pub fn load_from_zip<T: Float, D: ValidRangeDim>(
    zip_path: &str,
    gc: GalvoCharacteristics<T>,
    inverse_grid_scale: T,
) -> Result<ScanFieldCorrector<T, D>, String> {
    let file = std::fs::File::open(zip_path)
        .map_err(|e| format!("Failed to open ZIP archive: {zip_path}: {e}"))?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|e| format!("Failed to read ZIP: {e}"))?;

    // Read manifest
    let manifest_text = read_zip_entry(&mut archive, "manifest.json")?;
    let manifest: Manifest =
        serde_json::from_str(&manifest_text).map_err(|e| format!("JSON parse error: {e}"))?;

    // Validate galvo grids
    let rows = manifest.y_galvo_grid.2;
    let cols = manifest.x_galvo_grid.2;

    let mut files: Vec<String> = Vec::with_capacity(D::DIM);
    let mut domain_limits: [Limits<T>; LOOKUPDIM] = [
        Limits {
            low: T::zero(),
            high: T::zero(),
        };
        LOOKUPDIM
    ];

    if !gc.x_first {
        files.push(manifest.y_galvo_file.clone());
        files.push(manifest.x_galvo_file.clone());
        domain_limits[0] = Limits {
            low: T::from_f64(manifest.y_galvo_grid.0),
            high: T::from_f64(manifest.y_galvo_grid.1),
        };
        domain_limits[1] = Limits {
            low: T::from_f64(manifest.x_galvo_grid.0),
            high: T::from_f64(manifest.x_galvo_grid.1),
        };
    } else {
        files.push(manifest.x_galvo_file.clone());
        files.push(manifest.y_galvo_file.clone());
        domain_limits[0] = Limits {
            low: T::from_f64(manifest.x_galvo_grid.0),
            high: T::from_f64(manifest.x_galvo_grid.1),
        };
        domain_limits[1] = Limits {
            low: T::from_f64(manifest.y_galvo_grid.0),
            high: T::from_f64(manifest.y_galvo_grid.1),
        };
    }

    if D::DIM == 3 {
        let zfile = manifest
            .z_galvo_file
            .ok_or("range_dim==3 but z_galvo_file missing in manifest")?;
        files.push(zfile);
    }

    let domain_shape = [rows, cols];
    let mut data = Grid::<T, D>::new(domain_shape, domain_limits)
        .map_err(|e| format!("Invalid grid dimensions in manifest: {e}"))?;

    for (direction, fname) in files.iter().enumerate() {
        let contents = read_zip_entry(&mut archive, fname)?;
        let plane = parse_text_matrix::<T>(&contents, rows, cols)?;
        for i in 0..rows {
            for j in 0..cols {
                data.set([i, j, direction], plane[i][j]);
            }
        }
    }

    let frame_str = manifest.mm_frame.unwrap_or_default().to_lowercase();
    let frame = if frame_str.contains("laser") {
        MmFrame::Laser
    } else if frame_str.contains("build") {
        MmFrame::Build
    } else {
        return Err("Invalid mm_frame in manifest".into());
    };

    ScanFieldCorrector::new(data, frame, gc, inverse_grid_scale)
}

fn read_zip_entry<R: Read + std::io::Seek>(
    archive: &mut zip::ZipArchive<R>,
    name: &str,
) -> Result<String, String> {
    let mut entry = archive
        .by_name(name)
        .map_err(|e| format!("File not found in ZIP: {name}: {e}"))?;
    let mut contents = String::new();
    entry
        .read_to_string(&mut contents)
        .map_err(|e| format!("Failed to read {name}: {e}"))?;
    Ok(contents)
}
