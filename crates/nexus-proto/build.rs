fn main() -> Result<(), Box<dyn std::error::Error>> {
    let protoc = protoc_bin_vendored::protoc_bin_path()?;
    // SAFETY: build script runs single-threaded prior to compiling proto definitions.
    unsafe { std::env::set_var("PROTOC", protoc) };

    tonic_build::configure()
        .build_server(true)
        .build_client(true)
        .compile_protos(
            &[
                "../../proto/nexus_api.proto",
                "../../proto/nexus_driver.proto",
                "../../proto/nexus_worker.proto",
                "../../proto/nexus_raft.proto",
            ],
            &["../../proto"],
        )?;

    println!("cargo:rerun-if-changed=../../proto");
    Ok(())
}
