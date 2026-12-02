//! The strict registry entry decoder (§3.1): one refused value per error it
//! returns. Each value is the vectors' `active_entry` with one change.

use zcash_vote_delegate::{EntryDecodeError, ProxyDelegateEntry};

/// Each refused value, as hex, with the error the decoder returns for it.
#[test]
fn the_decoder_refuses_values_the_chain_could_not_have_written() {
    let invalid = |field| EntryDecodeError::InvalidValue { field };
    let cases = [
        (
            "ends inside the proof id",
            "081112149b3985d80f72fb4755938c12442168814cf85c2a2205616c6963652a1331373930303030303030303030303030",
            EntryDecodeError::Malformed,
        ),
        (
            "reserved field 3 is present",
            "081112149b3985d80f72fb4755938c12442168814cf85c2a18012205616c6963652a133137393030303030303030303030303030303040c0c407",
            EntryDecodeError::NonCanonical,
        ),
        (
            "index 0",
            "12149b3985d80f72fb4755938c12442168814cf85c2a2205616c6963652a133137393030303030303030303030303030303040c0c407",
            invalid("index"),
        ),
        (
            "a 19-byte address",
            "081112139b3985d80f72fb4755938c12442168814cf85c2205616c6963652a133137393030303030303030303030303030303040c0c407",
            invalid("address"),
        ),
        (
            "an uppercase handle",
            "081112149b3985d80f72fb4755938c12442168814cf85c2a2205416c6963652a133137393030303030303030303030303030303040c0c407",
            invalid("handle"),
        ),
        (
            "a proof id with a leading zero",
            "081112149b3985d80f72fb4755938c12442168814cf85c2a2205616c6963652a043031373940c0c407",
            invalid("proof_id"),
        ),
        (
            "status 3",
            "081112149b3985d80f72fb4755938c12442168814cf85c2a2205616c6963652a1331373930303030303030303030303030303030300340c0c407",
            invalid("status"),
        ),
    ];
    for (name, value, error) in cases {
        let value = hex::decode(value).unwrap();
        assert_eq!(ProxyDelegateEntry::decode(&value), Err(error), "{name}");
    }
}
