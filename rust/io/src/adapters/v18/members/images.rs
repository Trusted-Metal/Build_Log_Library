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

//! The camera frames of a build of members (section 3 of `docs/layouts/v18-members.md`; decisions of `docs/raw-contract-and-conversion.md`).
//!
//! * **A frame is an attachment**: the PNG `images/<camera>/layer_<NNNNN>/<phase>.png`, 8-bit or 16-bit grayscale. **Each camera and phase is a channel of the whole build**, as V17's
//!   phases are: its key is the camera and then the phase (`camera_1`, `Pre_Exposure`), it is of the kind image, and it is recorded in the layers that have a frame, one frame in each.
//! * **A frame is described from its header.** The format (rows, columns and the type of a pixel) comes from the first frame of the channel; a frame stored differently from it is
//!   `Corrupt` when it is read, and no pixel is read to describe a frame.
//! * **The pixels are as stored**: the PNG is decoded whole (it has no random access), and the region is cut from it, row-major, in the type the PNG holds.
//! * **The metadata answers first**: a channel the build does not have, or a layer with no frame of it, is `NotPresent` and no byte is read.

use std::collections::BTreeMap;

use build_log_model::{
    BuildMeta, ByLayer, ChannelDType, ChannelDescriptor, ChannelKey, ChannelKind, ColumnData,
    Error, ErrorKind, ImageData, ImageFormat, ImageRegion, ImageRequest, NumericType, Presence,
    ReadContext, Shared,
};

use super::super::layout;
use super::contents::{Contents, FileBytes};

fn corrupt(detail: String) -> Error {
    Error::new(ErrorKind::Corrupt { detail })
}

fn not_present(what: &str) -> Error {
    Error::new(ErrorKind::NotPresent {
        what: what.to_string(),
    })
}

/// How many bytes of a PNG hold what describes its frame: the signature and the header chunk.
const HEADER_BYTES: usize = 8 + 4 + 4 + 13;

/// The format of a frame, from the first bytes of its PNG.
fn format_of(head: &[u8]) -> Result<ImageFormat, Error> {
    const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    if head.len() < HEADER_BYTES || head[..8] != SIGNATURE || &head[12..16] != b"IHDR" {
        return Err(corrupt("a frame is not a PNG".to_string()));
    }
    let word = |at: usize| {
        u64::from(u32::from_be_bytes([
            head[at],
            head[at + 1],
            head[at + 2],
            head[at + 3],
        ]))
    };
    let (columns, rows, depth, colour) = (word(16), word(20), head[24], head[25]);
    let pixel = match (colour, depth) {
        (0, 8) => NumericType::U8,
        (0, 16) => NumericType::U16,
        _ => {
            return Err(corrupt(format!(
                "a frame is 8-bit or 16-bit grayscale, and this one has the colour type {colour} at {depth} bits"
            )))
        }
    };
    Ok(ImageFormat::new(rows, columns, pixel))
}

/// The image channels of the build, in the order of the cameras and phases, and the frames that could not be described (by the channel's key, and why).
pub(crate) fn channels(
    contents: &Contents,
    bytes: &FileBytes,
) -> (Vec<ChannelDescriptor>, Vec<(String, Error)>) {
    let mut found: BTreeMap<(String, &'static str), BTreeMap<u32, &str>> = BTreeMap::new();
    for name in contents.attachments.keys() {
        if let Some(member) = layout::parse_image_member(name) {
            found
                .entry((member.camera, member.phase))
                .or_default()
                .insert(member.layer, name.as_str());
        }
    }
    let mut channels = Vec::new();
    let mut failed = Vec::new();
    for ((camera, phase), layers) in found {
        let key = ChannelKey::new([camera.as_str(), phase]);
        let Some((_, first)) = layers.iter().next() else {
            continue;
        };
        let place = &contents.attachments[*first];
        let mut head = vec![0u8; HEADER_BYTES.min(place.size as usize)];
        let format = bytes
            .read_exact_at(place.offset, &mut head)
            .map_err(|e| corrupt(format!("reading the header of `{first}`: {e}")))
            .and_then(|()| format_of(&head));
        match format {
            Ok(format) => {
                let mut presence = ByLayer::new();
                for layer in layers.keys() {
                    presence.insert(build_log_model::LayerId(*layer), Presence::from_count(1));
                }
                channels.push(ChannelDescriptor::image(key, format).with_presence(presence));
            }
            Err(error) => failed.push((key.to_string(), error)),
        }
    }
    (channels, failed)
}

/// The member that holds the frame a request names, and the format the channel advertises for its frames. The metadata says whether it is recorded.
pub(crate) fn locate(
    build: &BuildMeta,
    request: &ImageRequest,
) -> Result<(String, ImageFormat), Error> {
    let channel = build
        .sensors
        .iter()
        .find(|c| c.key == request.channel && c.kind == ChannelKind::Image)
        .ok_or_else(|| not_present("the image channel"))?;
    match channel.presence.get(request.layer) {
        Some(Presence::Recorded { .. }) | Some(Presence::RecordedEmpty) => {}
        _ => return Err(not_present("the image in this layer")),
    }
    let format = match &channel.dtype {
        ChannelDType::Image(format) => format.clone(),
        _ => return Err(not_present("an image format for the channel")),
    };
    let member = match request.channel.segments.as_slice() {
        [camera, phase] => layout::image_member(camera, request.layer.0, phase),
        _ => None,
    }
    .ok_or_else(|| not_present("a camera and a phase of V18"))?;
    Ok((member, format))
}

/// The pixels of the region a request names, from the PNG of its frame.
pub(crate) fn decode(
    png_bytes: &[u8],
    request: &ImageRequest,
    expected: &ImageFormat,
    context: &ReadContext,
) -> Result<ImageData, Error> {
    context.check_cancelled()?;
    let mut reader = png::Decoder::new(std::io::Cursor::new(png_bytes))
        .read_info()
        .map_err(|e| corrupt(format!("a frame cannot be read: {e}")))?;
    let size = reader
        .output_buffer_size()
        .ok_or_else(|| corrupt("a frame is too large to hold".to_string()))?;
    let mut buffer = vec![0u8; size];
    let info = reader
        .next_frame(&mut buffer)
        .map_err(|e| corrupt(format!("a frame cannot be read: {e}")))?;
    let (rows, columns) = (u64::from(info.height), u64::from(info.width));
    let wide = match (info.color_type, info.bit_depth) {
        (png::ColorType::Grayscale, png::BitDepth::Eight) => false,
        (png::ColorType::Grayscale, png::BitDepth::Sixteen) => true,
        other => {
            return Err(corrupt(format!(
                "a frame is 8-bit or 16-bit grayscale, and this one is {other:?}"
            )))
        }
    };
    let wanted = request
        .region
        .clone()
        .unwrap_or_else(|| ImageRegion::whole(rows, columns));
    if !wanted.is_inside(rows, columns) {
        return Err(Error::new(ErrorKind::InvalidIndex {
            what: format!(
                "the region of rows {}..{} and columns {}..{} is outside a frame of {rows} rows by {columns} columns",
                wanted.rows.start, wanted.rows.end, wanted.columns.start, wanted.columns.end
            ),
        }));
    }
    // a channel has one format: a frame that is stored differently is not what the metadata says it is
    let pixel = if wide {
        NumericType::U16
    } else {
        NumericType::U8
    };
    if (rows, columns, pixel) != (expected.rows, expected.columns, expected.pixel) {
        return Err(corrupt(format!(
            "the frame is {rows} rows by {columns} columns of {pixel:?}, and the channel's frames are {} by {} of {:?}",
            expected.rows, expected.columns, expected.pixel
        )));
    }
    let bytes_per_pixel = if wide { 2 } else { 1 };
    let (first, last) = (wanted.columns.start as usize, wanted.columns.end as usize);
    let mut cut = Vec::with_capacity(wanted.pixels() as usize * bytes_per_pixel);
    for row in wanted.rows.start as usize..wanted.rows.end as usize {
        let line = &buffer[row * info.line_size..(row + 1) * info.line_size];
        cut.extend_from_slice(&line[first * bytes_per_pixel..last * bytes_per_pixel]);
    }
    let pixels = if wide {
        ColumnData::U16(Shared::new(
            cut.as_chunks::<2>()
                .0
                .iter()
                .map(|pair| u16::from_be_bytes(*pair))
                .collect(),
        ))
    } else {
        ColumnData::U8(Shared::new(cut))
    };
    ImageData::new(wanted, pixels)
}
