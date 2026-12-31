fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=proto");
    prost_build::Config::new()
        .protoc_executable(protoc_bin_vendored::protoc_bin_path()?)
        .type_attribute(
            ".relay.v1.TextMessage",
            "#[derive(serde::Serialize, serde::Deserialize)]",
        )
        .type_attribute(
            ".relay.v1.TextReply",
            "#[derive(serde::Serialize, serde::Deserialize)]",
        )
        .field_attribute(".relay.v1.TextMessage.command_result", "#[serde(default)]")
        .type_attribute(
            ".relay.v1.TextAttachment",
            "#[derive(serde::Serialize, serde::Deserialize)]",
        )
        .boxed(".relay.v1.TextMessage.attachment")
        .compile_protos(&["proto/relay/v1/envelope.proto"], &["proto"])?;
    Ok(())
}
