//! In-memory fix of InsightFace's SCRFD detector for tract 0.21.
//!
//! The upstream `det_500m.onnx` (opset 11) upsamples its FPN maps with two
//! `Resize` nodes driven by a computed `sizes` tensor. tract 0.21 turns those
//! into a pass-through, so every detection head gets garbage. Rather than
//! shipping a converted file, the daemon patches the downloaded upstream model
//! at load time: each `Resize` node becomes an equivalent `ConvTranspose`
//! (per-channel 2x2 ones kernel, stride 2, group = channels) and a matching
//! initializer is appended.
//!
//! Only the handful of protobuf fields involved are touched; every other byte
//! of the model is copied through unchanged (no protobuf crate needed).

const WIRE_VARINT: u8 = 0;
const WIRE_I64: u8 = 1;
const WIRE_LEN: u8 = 2;
const WIRE_I32: u8 = 5;

const CHANNELS: usize = 16;

fn read_varint(buf: &[u8], pos: &mut usize) -> Result<u64, String> {
    let mut result = 0u64;
    let mut shift = 0u32;
    loop {
        if *pos >= buf.len() {
            return Err("varint past end of buffer".into());
        }
        let b = buf[*pos];
        *pos += 1;
        result |= ((b & 0x7f) as u64) << shift;
        if b & 0x80 == 0 {
            break;
        }
        shift += 7;
        if shift > 63 {
            return Err("varint too long".into());
        }
    }
    Ok(result)
}

fn read_tag(buf: &[u8], pos: &mut usize) -> Result<(u32, u8), String> {
    let tag = read_varint(buf, pos)?;
    Ok(((tag >> 3) as u32, (tag & 7) as u8))
}

fn skip_value(buf: &[u8], pos: &mut usize, wire: u8) -> Result<(), String> {
    match wire {
        WIRE_VARINT => {
            read_varint(buf, pos)?;
        }
        WIRE_I64 => *pos += 8,
        WIRE_LEN => {
            let len = read_varint(buf, pos)? as usize;
            *pos += len;
        }
        WIRE_I32 => *pos += 4,
        other => return Err(format!("unsupported protobuf wire type {other}")),
    }
    if *pos > buf.len() {
        return Err("field past end of buffer".into());
    }
    Ok(())
}

fn write_varint(out: &mut Vec<u8>, mut v: u64) {
    loop {
        let mut b = (v & 0x7f) as u8;
        v >>= 7;
        if v != 0 {
            b |= 0x80;
        }
        out.push(b);
        if v == 0 {
            break;
        }
    }
}

fn write_len_field(out: &mut Vec<u8>, field: u32, payload: &[u8]) {
    write_varint(out, ((field as u64) << 3) | WIRE_LEN as u64);
    write_varint(out, payload.len() as u64);
    out.extend_from_slice(payload);
}

fn write_varint_field(out: &mut Vec<u8>, field: u32, value: u64) {
    write_varint(out, ((field as u64) << 3) | WIRE_VARINT as u64);
    write_varint(out, value);
}

/// Collect the string payloads of repeated `field` in a NodeProto.
fn node_string_field(node: &[u8], field: u32) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut pos = 0;
    while pos < node.len() {
        let (f, wire) = read_tag(node, &mut pos)?;
        if f == field && wire == WIRE_LEN {
            let len = read_varint(node, &mut pos)? as usize;
            let s = std::str::from_utf8(&node[pos..pos + len]).map_err(|e| e.to_string())?;
            out.push(s.to_string());
            pos += len;
        } else {
            skip_value(node, &mut pos, wire)?;
        }
    }
    Ok(out)
}

fn attr_ints(name: &str, values: &[i64]) -> Vec<u8> {
    // AttributeProto: name=1, ints=8 (packed), type=20 (INTS=7)
    let mut attr = Vec::new();
    write_len_field(&mut attr, 1, name.as_bytes());
    let mut packed = Vec::new();
    for v in values {
        write_varint(&mut packed, *v as u64);
    }
    write_len_field(&mut attr, 8, &packed);
    write_varint_field(&mut attr, 20, 7);
    attr
}

fn attr_int(name: &str, value: i64) -> Vec<u8> {
    // AttributeProto: name=1, i=3, type=20 (INT=2)
    let mut attr = Vec::new();
    write_len_field(&mut attr, 1, name.as_bytes());
    write_varint_field(&mut attr, 3, value as u64);
    write_varint_field(&mut attr, 20, 2);
    attr
}

fn weight_initializer(name: &str) -> Vec<u8> {
    // TensorProto: dims=1 (packed), data_type=2 (FLOAT=1), name=8, raw_data=9
    let mut tensor = Vec::new();
    let mut dims = Vec::new();
    for d in [CHANNELS as i64, 1, 2, 2] {
        write_varint(&mut dims, d as u64);
    }
    write_len_field(&mut tensor, 1, &dims);
    write_varint_field(&mut tensor, 2, 1);
    write_len_field(&mut tensor, 8, name.as_bytes());
    let ones: Vec<u8> = (0..CHANNELS * 2 * 2)
        .flat_map(|_| 1.0f32.to_le_bytes())
        .collect();
    write_len_field(&mut tensor, 9, &ones);
    tensor
}

fn convert_resize_node(node: &[u8], index: usize) -> Result<(Vec<u8>, String), String> {
    let inputs = node_string_field(node, 1)?;
    let outputs = node_string_field(node, 2)?;
    let name = node_string_field(node, 3)?.into_iter().next().unwrap_or_default();
    if inputs.is_empty() {
        return Err("Resize node without input".into());
    }
    let weight_name = format!("__faceunlock_upsample_{index}");
    let mut out = Vec::new();
    write_len_field(&mut out, 1, inputs[0].as_bytes());
    write_len_field(&mut out, 1, weight_name.as_bytes());
    for o in &outputs {
        write_len_field(&mut out, 2, o.as_bytes());
    }
    write_len_field(&mut out, 3, name.as_bytes());
    write_len_field(&mut out, 4, b"ConvTranspose");
    write_len_field(&mut out, 5, &attr_ints("kernel_shape", &[2, 2]));
    write_len_field(&mut out, 5, &attr_ints("strides", &[2, 2]));
    write_len_field(&mut out, 5, &attr_ints("pads", &[0, 0, 0, 0]));
    write_len_field(&mut out, 5, &attr_int("group", CHANNELS as i64));
    Ok((out, weight_name))
}

fn patch_graph(graph: &[u8]) -> Result<(Vec<u8>, usize), String> {
    let mut out = Vec::with_capacity(graph.len() + 1024);
    let mut pos = 0;
    let mut patched = 0usize;
    let mut weights: Vec<Vec<u8>> = Vec::new();
    while pos < graph.len() {
        let start = pos;
        let (field, wire) = read_tag(graph, &mut pos)?;
        if field == 1 && wire == WIRE_LEN {
            // NodeProto
            let len = read_varint(graph, &mut pos)? as usize;
            let node = &graph[pos..pos + len];
            pos += len;
            let op_type = node_string_field(node, 4)?.into_iter().next().unwrap_or_default();
            if op_type == "Resize" {
                let (node, weight_name) = convert_resize_node(node, patched)?;
                write_len_field(&mut out, 1, &node);
                weights.push(weight_initializer(&weight_name));
                patched += 1;
            } else {
                out.extend_from_slice(&graph[start..pos]);
            }
        } else {
            skip_value(graph, &mut pos, wire)?;
            out.extend_from_slice(&graph[start..pos]);
        }
    }
    for w in &weights {
        write_len_field(&mut out, 5, w);
    }
    Ok((out, patched))
}

/// Rewrite a SCRFD ONNX model so tract evaluates its upsamples correctly.
///
/// Returns the patched bytes, or an error when the model does not contain the
/// two `Resize` nodes the transformation expects (already-converted or
/// unexpected model files are reported so the caller can decide).
pub fn patch_scrfd(model: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(model.len() + 1024);
    let mut pos = 0;
    let mut patched = 0usize;
    while pos < model.len() {
        let start = pos;
        let (field, wire) = read_tag(model, &mut pos)?;
        if field == 7 && wire == WIRE_LEN {
            // GraphProto
            let len = read_varint(model, &mut pos)? as usize;
            let graph = &model[pos..pos + len];
            pos += len;
            let (graph, count) = patch_graph(graph)?;
            write_len_field(&mut out, 7, &graph);
            patched += count;
        } else {
            skip_value(model, &mut pos, wire)?;
            out.extend_from_slice(&model[start..pos]);
        }
    }
    if patched == 0 {
        return Err("no Resize node found: not an upstream SCRFD model".into());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn varint_roundtrip() {
        for v in [0u64, 1, 127, 128, 300, 16384, u32::MAX as u64] {
            let mut buf = Vec::new();
            write_varint(&mut buf, v);
            let mut pos = 0;
            assert_eq!(read_varint(&buf, &mut pos).unwrap(), v);
            assert_eq!(pos, buf.len());
        }
    }

    #[test]
    fn attribute_encoding() {
        let a = attr_int("group", 16);
        assert_eq!(a[0], (1 << 3) | WIRE_LEN); // name field
        let b = attr_ints("strides", &[2, 2]);
        assert!(b.windows(2).any(|w| w == [2, 2])); // packed values
    }

    #[test]
    fn resize_node_is_rewritten() {
        let mut node = Vec::new();
        write_len_field(&mut node, 1, b"x");
        write_len_field(&mut node, 1, b"sizes");
        write_len_field(&mut node, 2, b"y");
        write_len_field(&mut node, 3, b"Resize_1");
        write_len_field(&mut node, 4, b"Resize");
        let (converted, weight) = convert_resize_node(&node, 0).unwrap();
        assert_eq!(weight, "__faceunlock_upsample_0");
        let op = node_string_field(&converted, 4).unwrap();
        assert_eq!(op, vec!["ConvTranspose".to_string()]);
        let inputs = node_string_field(&converted, 1).unwrap();
        assert_eq!(inputs, vec!["x".to_string(), weight]);
        assert_eq!(node_string_field(&converted, 2).unwrap(), vec!["y".to_string()]);
    }
}
