ADDED: `TorClient::forget_hs_client_state` and `TorClient::forget_all_hs_client_state` (with `onion-service-client`).
BREAKING: The `onion-service-client` feature now enables `vanguards`, so onion service connections use (lite) vanguards by default.
BREAKING: (`error_detail`) `ErrorDetail::ObtainHsCircuit` has a redacted `service: String` instead of `hsid: HsId`.
ADDED: `TorClientConfigBuilder::in_memory` and `StorageConfigBuilder::in_memory`, to keep all state and caches in memory.
BREAKING: `DirMgrConfig` has a new field, `in_memory`.
