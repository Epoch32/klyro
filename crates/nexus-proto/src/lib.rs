#![allow(clippy::result_large_err)]

pub mod api {
    tonic::include_proto!("nexus.api.v1");
}

pub mod driver {
    tonic::include_proto!("nexus.driver.v1");
}

pub mod worker {
    tonic::include_proto!("nexus.worker.v1");
}

pub mod raft {
    tonic::include_proto!("nexus.raft.v1");
}
