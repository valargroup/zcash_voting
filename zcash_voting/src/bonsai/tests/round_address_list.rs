use super::fixtures::{list_file, round_setup, signed_round, spending_key, CHAIN_ID};
use crate::bonsai::{RoundAddressList, RoundAddressListError, RoundSetup};

const REFUSED: Result<RoundAddressList, RoundAddressListError> =
    Err(RoundAddressListError::WrongRoundId);

#[test]
fn the_signed_rounds_own_list_is_accepted() {
    let setup = round_setup([3; 32], 54);
    let list = RoundAddressList::authenticate(&signed_round(&setup), CHAIN_ID, &setup).unwrap();
    assert_eq!((list.root(), list.size()), ([3; 32], 54));
}

/// A server that singles voters out sends a short list with its true root.
#[test]
fn a_fake_list_with_its_own_matching_root_is_refused() {
    let alice = (spending_key(1).commitment(), 67);
    let (_, real_root) = list_file(&[alice, ([0x22; 32], 40)]);
    let signed = signed_round(&round_setup(real_root, 2));

    let (_, fake_root) = list_file(&[alice]);
    let fake = round_setup(fake_root, 1);
    assert_eq!(
        RoundAddressList::authenticate(&signed, CHAIN_ID, &fake),
        REFUSED
    );
}

#[test]
fn any_changed_detail_is_refused() {
    let setup = round_setup([3; 32], 54);
    let signed = signed_round(&setup);
    let changes: [fn(&mut RoundSetup); 9] = [
        |round| round.created_at_height += 1,
        |round| round.snapshot_blockhash[0] ^= 1,
        |round| round.proposals_hash[0] ^= 1,
        |round| round.vote_end_time += 1,
        |round| round.nullifier_imt_root[0] ^= 1,
        |round| round.nc_root[0] ^= 1,
        |round| round.address_list_root[0] ^= 1,
        |round| round.address_list_size += 1,
        |round| round.address_list_root = [0xFF; 32],
    ];
    for change in changes {
        let mut changed = setup;
        change(&mut changed);
        assert_eq!(
            RoundAddressList::authenticate(&signed, CHAIN_ID, &changed),
            REFUSED
        );
    }
    assert_eq!(
        RoundAddressList::authenticate(&signed, "other-chain", &setup),
        REFUSED
    );
}
