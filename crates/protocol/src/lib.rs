pub mod control;

pub mod v1 {
    include!(concat!(env!("OUT_DIR"), "/relay.v1.rs"));

    pub const PROTOCOL_MAJOR: u32 = 1;
    pub const MAX_REALTIME_BYTES: usize = 64 * 1024;
    pub const DIRECT_RESUME_HEADER: &str = "relay-direct-resume";
    pub const MAX_TEXT_BYTES: usize = 4096;
}
