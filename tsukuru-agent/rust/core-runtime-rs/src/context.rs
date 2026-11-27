use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::HashMap;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RpgState {
    pub settings: Map<String, Value>,
    pub gb: Map<String, Value>,
    pub extern_msg: HashMap<String, String>,
    pub use_extern_msg: bool,
    pub extern_msg_keys: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WolfExtStr {
    pub pos1: i64,
    pub pos2: i64,
    pub pos3: i64,
    pub str: Vec<u8>,
    pub len: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WolfExtDataEntry {
    pub str: WolfExtStr,
    pub source_file: String,
    pub extract_file: String,
    pub ends_with_null: bool,
    pub text_line_number: Vec<i64>,
    pub code_str: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WolfState {
    pub source_dir: String,
    pub metadata_ver: i32,
    pub ext_data: Vec<WolfExtDataEntry>,
    pub cache: HashMap<String, Vec<u8>>,
    pub keyvalue: Option<Value>,
}

impl Default for WolfState {
    fn default() -> Self {
        Self {
            source_dir: String::new(),
            metadata_ver: -1,
            ext_data: Vec::new(),
            cache: HashMap::new(),
            keyvalue: None,
        }
    }
}
