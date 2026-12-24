//! Android Auto protobuf message types.
//!
//! Generated at build time by `prost` from the vendored open-android-auto
//! schema under `proto/oaa` (GPL-3.0-or-later; see the per-file SPDX headers).
//! The module tree mirrors the proto packages `oaa.proto.{data,enums,ids,
//! messages}` so prost's cross-package references resolve.
//!
//! The generated modules carry a blanket clippy allow: they are machine output,
//! not hand-written logic, so the project lint policy does not apply to them.

pub mod oaa {
    pub mod proto {
        #[allow(clippy::all, clippy::pedantic, clippy::nursery)]
        pub mod data {
            include!(concat!(env!("OUT_DIR"), "/oaa.proto.data.rs"));
        }
        #[allow(clippy::all, clippy::pedantic, clippy::nursery)]
        pub mod enums {
            include!(concat!(env!("OUT_DIR"), "/oaa.proto.enums.rs"));
        }
        #[allow(clippy::all, clippy::pedantic, clippy::nursery)]
        pub mod ids {
            include!(concat!(env!("OUT_DIR"), "/oaa.proto.ids.rs"));
        }
        #[allow(clippy::all, clippy::pedantic, clippy::nursery)]
        pub mod messages {
            include!(concat!(env!("OUT_DIR"), "/oaa.proto.messages.rs"));
        }
    }
}

pub use oaa::proto::{data, enums, ids, messages};

#[cfg(test)]
mod tests {
    use crate::messages::ServiceDiscoveryResponse;
    use prost::Message;

    #[test]
    fn service_discovery_response_round_trips() {
        let response = ServiceDiscoveryResponse {
            head_unit_name: Some("mib1-aa".to_owned()),
            car_model: Some("first-gen MIB".to_owned()),
            probe_for_support: Some(true),
            ..Default::default()
        };
        let bytes = response.encode_to_vec();
        let decoded = ServiceDiscoveryResponse::decode(bytes.as_slice()).unwrap();
        assert_eq!(decoded, response);
        assert_eq!(decoded.head_unit_name.as_deref(), Some("mib1-aa"));
    }

    #[test]
    fn channel_open_round_trips() {
        use crate::messages::{ChannelOpenRequest, ChannelOpenResponse};

        let request = ChannelOpenRequest {
            priority: 0,
            channel_id: 3,
        };
        let bytes = request.encode_to_vec();
        assert_eq!(
            ChannelOpenRequest::decode(bytes.as_slice()).unwrap(),
            request
        );

        let response = ChannelOpenResponse { status: 0 };
        let bytes = response.encode_to_vec();
        assert_eq!(
            ChannelOpenResponse::decode(bytes.as_slice()).unwrap(),
            response
        );
    }
}
