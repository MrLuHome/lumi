//! 最小 ONNX protobuf **只读**解析器（S1.1）。
//!
//! 为什么自己读 protobuf 而不依赖 tract：
//! - 准入链需要「不编译模型」就能拿到 ir_version / opset / 输入输出形状；
//! - S1 之后 tract 会被删除，inspect 能力不能跟着消失；
//! - 只读路径不链接 ONNX Runtime、不加载 dylib，损坏文件不会把进程带崩。
//!
//! 只解析 LUMI 实际登记模型会用到的最小字段集合（ModelProto / GraphProto /
//! ValueInfoProto / TypeProto.Tensor / TensorShapeProto / 少量 initializer 名称），
//! 其余字段一律按 wire type 跳过。任何越界 / 非法长度都返回错误，绝不 panic。
//!
//! 形状中的动态维记为 `0`（与 `TensorSpec` 的通配约定一致），同时在
//! `declarations` 里保留原始 `?` / 符号名描述，避免「零维标量」与「未知维」混淆。

use std::collections::HashSet;
use std::path::Path;

use super::error::InferenceError;

/// 单个模型文件上限。超过直接拒绝，避免把内存打爆。
const MAX_MODEL_BYTES: u64 = 1024 * 1024 * 1024;

/// ONNX `TensorProto.DataType` 中 FLOAT 的枚举值。
const DT_FLOAT: i32 = 1;

/// 一个已解析的输入 / 输出描述。
#[derive(Debug, Clone)]
pub struct OnnxValueInfo {
    pub name: String,
    /// ONNX 的 elem_type；`None` 表示没有声明 tensor_type。
    pub elem_type: Option<i32>,
    /// 具体维；动态维为 0。
    pub shape: Vec<usize>,
    /// 人可读形状，动态维显示 `?` 或符号名。
    pub shape_description: String,
    /// 是否含有动态维。
    pub dynamic: bool,
}

/// 只读的模型结构视图。
#[derive(Debug, Clone)]
pub struct OnnxGraphInfo {
    pub ir_version: Option<i64>,
    pub opset: Option<i64>,
    pub operator_count: usize,
    pub inputs: Vec<OnnxValueInfo>,
    pub outputs: Vec<OnnxValueInfo>,
    /// 未能表达成 F32 张量的原始声明（非 F32 dtype、动态维等）。
    pub declarations: Vec<String>,
}

impl OnnxGraphInfo {
    /// 用于契约比对的输入形状（动态维为 0）。
    pub fn input_shapes(&self) -> Vec<Vec<usize>> {
        self.inputs
            .iter()
            .map(|value| value.shape.clone())
            .collect()
    }

    /// 用于契约比对的输出形状（动态维为 0）。
    pub fn output_shapes(&self) -> Vec<Vec<usize>> {
        self.outputs
            .iter()
            .map(|value| value.shape.clone())
            .collect()
    }

    /// 输出名（与 `output_shapes()` 一一对应），用于拒绝「head 顺序被换掉」的模型。
    pub fn output_names(&self) -> Vec<&str> {
        self.outputs
            .iter()
            .map(|value| value.name.as_str())
            .collect()
    }
}

/// 读取并解析一个 ONNX 文件。错误带模型 ID，便于 UI 直接显示。
pub fn parse_file(path: &Path, model_id: &str) -> Result<OnnxGraphInfo, InferenceError> {
    let metadata = std::fs::metadata(path).map_err(|error| InferenceError::ModelLoadFailed {
        model_id: model_id.to_string(),
        detail: format!("读取模型元数据失败：{error}"),
    })?;
    if !metadata.is_file() {
        return Err(InferenceError::ModelLoadFailed {
            model_id: model_id.to_string(),
            detail: format!("模型路径不是文件：{}", path.display()),
        });
    }
    if metadata.len() > MAX_MODEL_BYTES {
        return Err(InferenceError::ModelCorrupt {
            model_id: model_id.to_string(),
            detail: format!(
                "模型文件 {} 字节超过上限 {} 字节",
                metadata.len(),
                MAX_MODEL_BYTES
            ),
        });
    }
    let bytes = std::fs::read(path).map_err(|error| InferenceError::ModelLoadFailed {
        model_id: model_id.to_string(),
        detail: format!("读取模型文件失败：{error}"),
    })?;
    parse_bytes(&bytes).map_err(|detail| InferenceError::ModelCorrupt {
        model_id: model_id.to_string(),
        detail,
    })
}

/// 解析 ONNX `ModelProto` 字节。
pub fn parse_bytes(bytes: &[u8]) -> Result<OnnxGraphInfo, String> {
    let mut reader = Reader::new(bytes);
    let mut info = OnnxGraphInfo {
        ir_version: None,
        opset: None,
        operator_count: 0,
        inputs: Vec::new(),
        outputs: Vec::new(),
        declarations: Vec::new(),
    };
    let mut graph_seen = false;
    while !reader.eof() {
        let (field, wire) = reader.key()?;
        match (field, wire) {
            (1, 0) => info.ir_version = Some(reader.varint()? as i64),
            (7, 2) => {
                let graph = reader.bytes()?;
                parse_graph(graph, &mut info)?;
                graph_seen = true;
            }
            (8, 2) => {
                let opset = reader.bytes()?;
                if let Some(version) = parse_opset(opset)? {
                    info.opset = Some(info.opset.map_or(version, |old| old.max(version)));
                }
            }
            _ => reader.skip(wire)?,
        }
    }
    if !graph_seen {
        return Err("ONNX 文件缺少 graph 字段".to_string());
    }
    Ok(info)
}

fn parse_opset(bytes: &[u8]) -> Result<Option<i64>, String> {
    let mut reader = Reader::new(bytes);
    let mut version = None;
    while !reader.eof() {
        let (field, wire) = reader.key()?;
        match (field, wire) {
            (2, 0) => version = Some(reader.varint()? as i64),
            _ => reader.skip(wire)?,
        }
    }
    Ok(version)
}

fn parse_graph(bytes: &[u8], info: &mut OnnxGraphInfo) -> Result<(), String> {
    let mut reader = Reader::new(bytes);
    let mut initializers: HashSet<String> = HashSet::new();
    while !reader.eof() {
        let (field, wire) = reader.key()?;
        match (field, wire) {
            (1, 2) => {
                // 只统计算子数量，不递归解析节点。
                reader.bytes()?;
                info.operator_count += 1;
            }
            (5, 2) => {
                if let Some(name) = parse_tensor_name(reader.bytes()?)? {
                    initializers.insert(name);
                }
            }
            (11, 2) => {
                let value = parse_value_info(reader.bytes()?)?;
                // 老式导出器会把 initializer 同时列进 graph.input，ONNX Runtime 会把
                // 它们当常量而不是可喂输入；这里对齐 ORT/tract 的行为。
                if !initializers.contains(&value.name) {
                    info.inputs.push(value);
                }
            }
            (12, 2) => {
                let value = parse_value_info(reader.bytes()?)?;
                info.outputs.push(value);
            }
            _ => reader.skip(wire)?,
        }
    }
    // initializer 可能出现在 input 之后（protobuf 字段顺序不保证），最后再过滤一次。
    info.inputs
        .retain(|value| !initializers.contains(&value.name));
    annotate_specs(info, "input", true);
    annotate_specs(info, "output", false);
    Ok(())
}

/// 把 ValueInfo 转成「可表达的 F32 张量声明 + 不可表达项的原始说明」。
fn annotate_specs(info: &mut OnnxGraphInfo, role: &str, is_input: bool) {
    let values = if is_input {
        &mut info.inputs
    } else {
        &mut info.outputs
    };
    for (index, value) in values.iter_mut().enumerate() {
        if value.elem_type != Some(DT_FLOAT) {
            info.declarations.push(format!(
                "{role}[{index}] {}：dtype {:?} 不是 F32，TensorSpec 只支持 F32",
                value.shape_description, value.elem_type
            ));
            continue;
        }
        info.declarations.push(format!(
            "{role}[{index}] {}：值域与通道顺序未由 ONNX 声明，需模型卡补充",
            value.shape_description
        ));
    }
}

fn parse_tensor_name(bytes: &[u8]) -> Result<Option<String>, String> {
    let mut reader = Reader::new(bytes);
    let mut name = None;
    while !reader.eof() {
        let (field, wire) = reader.key()?;
        match (field, wire) {
            (8, 2) => name = Some(reader.string()?),
            _ => reader.skip(wire)?,
        }
    }
    Ok(name)
}

fn parse_value_info(bytes: &[u8]) -> Result<OnnxValueInfo, String> {
    let mut reader = Reader::new(bytes);
    let mut name = String::new();
    let mut elem_type = None;
    let mut shape = Vec::new();
    let mut shape_description = "标量".to_string();
    let mut dynamic = false;
    while !reader.eof() {
        let (field, wire) = reader.key()?;
        match (field, wire) {
            (1, 2) => name = reader.string()?,
            (2, 2) => {
                let parsed = parse_type(reader.bytes()?)?;
                elem_type = parsed.elem_type;
                shape = parsed.shape;
                shape_description = parsed.shape_description;
                dynamic = parsed.dynamic;
            }
            _ => reader.skip(wire)?,
        }
    }
    Ok(OnnxValueInfo {
        name,
        elem_type,
        shape,
        shape_description,
        dynamic,
    })
}

struct ParsedTensorType {
    elem_type: Option<i32>,
    shape: Vec<usize>,
    shape_description: String,
    dynamic: bool,
}

fn parse_type(bytes: &[u8]) -> Result<ParsedTensorType, String> {
    let mut reader = Reader::new(bytes);
    let mut parsed = ParsedTensorType {
        elem_type: None,
        shape: Vec::new(),
        shape_description: "未知".to_string(),
        dynamic: false,
    };
    while !reader.eof() {
        let (field, wire) = reader.key()?;
        match (field, wire) {
            (1, 2) => {
                let tensor = reader.bytes()?;
                parse_tensor_type(tensor, &mut parsed)?;
            }
            _ => reader.skip(wire)?,
        }
    }
    Ok(parsed)
}

fn parse_tensor_type(bytes: &[u8], parsed: &mut ParsedTensorType) -> Result<(), String> {
    let mut reader = Reader::new(bytes);
    while !reader.eof() {
        let (field, wire) = reader.key()?;
        match (field, wire) {
            (1, 0) => parsed.elem_type = Some(reader.varint()? as i32),
            (2, 2) => {
                let (shape, description, dynamic) = parse_shape(reader.bytes()?)?;
                parsed.shape = shape;
                parsed.shape_description = description;
                parsed.dynamic = dynamic;
            }
            _ => reader.skip(wire)?,
        }
    }
    Ok(())
}

fn parse_shape(bytes: &[u8]) -> Result<(Vec<usize>, String, bool), String> {
    let mut reader = Reader::new(bytes);
    let mut shape = Vec::new();
    let mut descriptions = Vec::new();
    let mut dynamic = false;
    while !reader.eof() {
        let (field, wire) = reader.key()?;
        match (field, wire) {
            (1, 2) => {
                let dim = parse_dimension(reader.bytes()?)?;
                match dim {
                    Some(value) if value >= 0 => {
                        shape.push(value as usize);
                        descriptions.push(value.to_string());
                    }
                    Some(value) => {
                        dynamic = true;
                        shape.push(0);
                        descriptions.push(value.to_string());
                    }
                    None => {
                        dynamic = true;
                        shape.push(0);
                        descriptions.push("?".to_string());
                    }
                }
            }
            _ => reader.skip(wire)?,
        }
    }
    let description = if descriptions.is_empty() {
        "标量".to_string()
    } else {
        format!("[{}]", descriptions.join(", "))
    };
    Ok((shape, description, dynamic))
}

/// 维要么是具体值，要么是符号名；两者都没有就是动态维。
fn parse_dimension(bytes: &[u8]) -> Result<Option<i64>, String> {
    let mut reader = Reader::new(bytes);
    let mut value = None;
    let mut symbol: Option<String> = None;
    while !reader.eof() {
        let (field, wire) = reader.key()?;
        match (field, wire) {
            (1, 0) => value = Some(reader.varint()? as i64),
            (2, 2) => symbol = Some(reader.string()?),
            _ => reader.skip(wire)?,
        }
    }
    if let Some(value) = value {
        return Ok(Some(value));
    }
    if symbol.is_some() {
        return Ok(None);
    }
    Ok(None)
}

/// protobuf wire 读取器：所有长度都做越界检查。
struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn eof(&self) -> bool {
        self.pos >= self.data.len()
    }

    fn key(&mut self) -> Result<(u32, u8), String> {
        let raw = self.varint()?;
        let field = (raw >> 3) as u32;
        let wire = (raw & 0x7) as u8;
        if field == 0 {
            return Err("protobuf 字段号为 0（非法）".to_string());
        }
        Ok((field, wire))
    }

    fn varint(&mut self) -> Result<u64, String> {
        let mut result = 0u64;
        let mut shift = 0u32;
        loop {
            if shift >= 64 {
                return Err("protobuf varint 超过 64 位".to_string());
            }
            let byte = *self
                .data
                .get(self.pos)
                .ok_or_else(|| "protobuf 数据意外结束（varint）".to_string())?;
            self.pos += 1;
            result |= u64::from(byte & 0x7F) << shift;
            if byte & 0x80 == 0 {
                break;
            }
            shift += 7;
        }
        Ok(result)
    }

    fn bytes(&mut self) -> Result<&'a [u8], String> {
        let length = self.varint()? as usize;
        let end = self
            .pos
            .checked_add(length)
            .ok_or_else(|| "protobuf 长度溢出".to_string())?;
        if end > self.data.len() {
            return Err("protobuf 数据意外结束（length-delimited）".to_string());
        }
        let slice = &self.data[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn string(&mut self) -> Result<String, String> {
        let bytes = self.bytes()?;
        String::from_utf8(bytes.to_vec())
            .map_err(|error| format!("protobuf 字符串不是 UTF-8：{error}"))
    }

    fn skip(&mut self, wire: u8) -> Result<(), String> {
        match wire {
            0 => {
                self.varint()?;
            }
            1 => {
                self.pos = self.pos.checked_add(8).ok_or("protobuf 越界")?;
                if self.pos > self.data.len() {
                    return Err("protobuf 数据意外结束（64-bit）".to_string());
                }
            }
            2 => {
                self.bytes()?;
            }
            5 => {
                self.pos = self.pos.checked_add(4).ok_or("protobuf 越界")?;
                if self.pos > self.data.len() {
                    return Err("protobuf 数据意外结束（32-bit）".to_string());
                }
            }
            other => return Err(format!("protobuf wire type {other} 非法")),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn selfie_path() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("resources/models/skin/selfie_multiclass_256x256.onnx")
    }

    fn yunet_path() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("resources/models/yunet/face_detection_yunet_2023mar.onnx")
    }

    #[test]
    fn parses_selfie_contract_without_ort() {
        let info = parse_file(&selfie_path(), "skin").expect("解析 selfie 模型");
        assert_eq!(info.input_shapes(), vec![vec![1, 3, 256, 256]]);
        assert_eq!(info.output_shapes(), vec![vec![1, 6, 256, 256]]);
        assert!(info.ir_version.unwrap_or_default() >= 3);
        assert!(info.opset.unwrap_or_default() >= 11);
        assert!(info.operator_count > 0);
        assert!(!info.output_names()[0].is_empty());
    }

    #[test]
    fn parses_yunet_multi_head_contract() {
        let info = parse_file(&yunet_path(), "yunet").expect("解析 YuNet 模型");
        assert_eq!(info.input_shapes(), vec![vec![1, 3, 640, 640]]);
        assert_eq!(info.outputs.len(), 12);
    }

    #[test]
    fn rejects_truncated_and_garbage_files() {
        let dir = std::env::temp_dir().join("lumi-onnx-proto-test");
        std::fs::create_dir_all(&dir).unwrap();
        let corrupt = dir.join("corrupt.onnx");
        std::fs::write(&corrupt, b"not-an-onnx-model").unwrap();
        let error = parse_file(&corrupt, "corrupt").unwrap_err();
        assert_eq!(error.code(), "E_MODEL_CORRUPT");

        let truncated = dir.join("truncated.onnx");
        std::fs::write(&truncated, [0x3a, 0x80]).unwrap();
        let error = parse_file(&truncated, "truncated").unwrap_err();
        assert_eq!(error.code(), "E_MODEL_CORRUPT");
    }

    #[test]
    fn rejects_missing_file_with_load_code() {
        let error = parse_file(Path::new("/nonexistent/x.onnx"), "missing").unwrap_err();
        assert_eq!(error.code(), "E_MODEL_LOAD");
    }
}
