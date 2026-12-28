pub mod control;

pub mod v1 {
    include!(concat!(env!("OUT_DIR"), "/relay.v1.rs"));

    pub const PROTOCOL_MAJOR: u32 = 1;
}
