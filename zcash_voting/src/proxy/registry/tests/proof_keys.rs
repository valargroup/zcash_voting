//! The store key a registry request proves and the values it admits
//! (contract §11.6).

use zcash_vote_delegate::delegate_entry_store_key;

use crate::proxy::registry::{RegistryProofRequest, MAX_REGISTRY_ENTRY_BYTES};

#[test]
fn an_entry_request_proves_the_entry_s_store_key() {
    for delegate_index in [1, 17, u32::MAX] {
        assert_eq!(
            RegistryProofRequest { delegate_index }.store_key(),
            delegate_entry_store_key(delegate_index)
        );
    }
}

#[test]
fn an_entry_admits_one_byte_to_its_size_cap() {
    let entry = RegistryProofRequest { delegate_index: 1 };
    assert!(entry.admits(&[1]));
    assert!(entry.admits(&vec![1; MAX_REGISTRY_ENTRY_BYTES]));
    assert!(!entry.admits(&vec![1; MAX_REGISTRY_ENTRY_BYTES + 1]));
    assert!(!entry.admits(&[]));
}
