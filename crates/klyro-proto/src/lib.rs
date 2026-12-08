#![allow(clippy::result_large_err)]

pub mod api {
    tonic::include_proto!("klyro.api.v1");
}

pub mod raft {
    tonic::include_proto!("klyro.raft.v1");
}
