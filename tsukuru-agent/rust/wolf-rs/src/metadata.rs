use flate2::{write::ZlibEncoder, Compression};
use indexmap::IndexMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::{fmt, io::Read, ops::Deref};

// rmp-serde accepts positional arrays for structs. Node reads these records
// by property name, so accepting positional records would change validation.
fn named_map<'de, T: Deserialize<'de>, D: Deserializer<'de>>(de: D) -> Result<T, D::Error> {
    struct Named<T>(std::marker::PhantomData<T>);
    impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for Named<T> {
        type Value = T;
        fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
            formatter.write_str("a MessagePack map")
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(self, map: A) -> Result<T, A::Error> {
            T::deserialize(serde::de::value::MapAccessDeserializer::new(map))
        }
    }
    de.deserialize_map(Named(std::marker::PhantomData))
}

fn read_entries<'de, D: Deserializer<'de>>(de: D) -> Result<Vec<Entry>, D::Error> {
    #[derive(Deserialize)]
    #[serde(transparent)]
    struct NamedEntry(#[serde(deserialize_with = "named_map")] Entry);
    Ok(Vec::<NamedEntry>::deserialize(de)?
        .into_iter()
        .map(|e| e.0)
        .collect())
}

#[derive(Debug, Clone, PartialEq)]
pub struct ByteBuf(pub Vec<u8>);

impl Deref for ByteBuf {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.0
    }
}

impl AsRef<[u8]> for ByteBuf {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

impl Serialize for ByteBuf {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bytes(&self.0)
    }
}

impl<'de> Deserialize<'de> for ByteBuf {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Binary;
        impl<'de> serde::de::Visitor<'de> for Binary {
            type Value = ByteBuf;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a MessagePack binary value")
            }
            fn visit_bytes<E: serde::de::Error>(self, bytes: &[u8]) -> Result<ByteBuf, E> {
                Ok(ByteBuf(bytes.to_vec()))
            }
        }
        deserializer.deserialize_bytes(Binary)
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Span {
    pub pos1: usize,
    pub pos2: usize,
    pub pos3: usize,
    pub str: ByteBuf,
    pub len: usize,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    #[serde(deserialize_with = "named_map")]
    pub str: Span,
    pub source_file: String,
    pub extract_file: String,
    #[serde(default)]
    pub ends_with_null: bool,
    pub text_line_number: Vec<usize>,
    #[serde(default)]
    pub code_str: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Version {
    pub ver: i32,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct WolfMetadata {
    #[serde(deserialize_with = "read_entries")]
    pub ext: Vec<Entry>,
    #[serde(deserialize_with = "named_map")]
    pub cache: IndexMap<String, ByteBuf>,
    #[serde(deserialize_with = "named_map")]
    pub meta: Version,
}

pub fn encode(metadata: &WolfMetadata) -> Result<Vec<u8>, String> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    rmp_serde::encode::write_named(&mut encoder, metadata).map_err(|err| err.to_string())?;
    encoder.finish().map_err(|err| err.to_string())
}

pub fn decode(bytes: &[u8]) -> Result<WolfMetadata, String> {
    let mut decoder = flate2::read::ZlibDecoder::new(bytes);
    let metadata = named_map(&mut rmp_serde::Deserializer::new(&mut decoder))
        .map_err(|err| err.to_string())?;
    if decoder.read(&mut [0]).map_err(|err| err.to_string())? != 0 {
        return Err("trailing MessagePack data".into());
    }
    Ok(metadata)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packed_sample() -> Vec<u8> {
        encode(&WolfMetadata {
            ext: Vec::new(),
            cache: IndexMap::new(),
            meta: Version { ver: 3 },
        })
        .unwrap()
    }

    #[test]
    fn metadata_rejects_truncated_zlib_and_invalid_messagepack_shapes() {
        let valid = packed_sample();
        assert_eq!(decode(&valid).unwrap().meta.ver, 3);
        for end in 0..valid.len() {
            assert!(
                decode(&valid[..end]).is_err(),
                "incomplete envelope accepted at {end}"
            );
        }
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        let tuple = (
            Vec::<Entry>::new(),
            IndexMap::<String, ByteBuf>::new(),
            Version { ver: 3 },
        );
        rmp_serde::encode::write_named(&mut encoder, &tuple).unwrap();
        assert!(decode(&encoder.finish().unwrap()).is_err());
    }
}
