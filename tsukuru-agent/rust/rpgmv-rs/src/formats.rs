mod assets;
mod deflate;
mod encoding;
mod font;
mod mapping;
mod yaml;

pub use assets::{decrypt_dir, decrypt_dir_with_context, encrypt_dir, encrypt_dir_with_context};
pub use deflate::compress as compress_mapping_bytes;
pub use encoding::decode_external_text;
pub use font::{change_font_size, install_font, themes};
pub use mapping::inflate as inflate_mapping_bytes;
pub use mapping::{read_mapping_file, serialize_mapping, write_mapping};
pub use yaml::{dump_yaml, load_yaml};

use core_policy_rs::types::{error_codes, OperationError};

fn internal(cause: impl std::fmt::Display) -> OperationError {
    OperationError::new(error_codes::INTERNAL, cause.to_string(), None)
}
