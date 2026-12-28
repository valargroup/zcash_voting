use crate::bonsai::RoundSetup;

const CHAIN: &str = "svote-test";

fn setup() -> RoundSetup {
    RoundSetup {
        created_at_height: 1000,
        snapshot_blockhash: [0xAA; 32],
        proposals_hash: [0xBB; 32],
        vote_end_time: 2_000_000,
        nullifier_imt_root: [1; 32],
        nc_root: [2; 32],
        address_list_root: [3; 32],
        address_list_size: 54,
    }
}

/// `TestBonsaiRoundIDIsFrozen` in `vote-sdk` pins the same value on the chain's side.
#[test]
fn round_id_matches_the_voting_chain() {
    assert_eq!(
        hex::encode(setup().round_id(CHAIN).unwrap()),
        "4c122fade378649894cb99630d855cfc8a091002189252ae05dd73111f52f000"
    );
}

#[test]
fn round_id_commits_to_every_part_of_the_setup() {
    let changes: [fn(&mut RoundSetup); 8] = [
        |round| round.created_at_height += 1,
        |round| round.snapshot_blockhash[31] ^= 1,
        |round| round.proposals_hash[0] ^= 1,
        |round| round.vote_end_time += 1,
        |round| round.nullifier_imt_root[0] ^= 1,
        |round| round.nc_root[0] ^= 1,
        |round| round.address_list_root[0] ^= 1,
        |round| round.address_list_size += 1,
    ];
    let mut ids = vec![setup().round_id(CHAIN), setup().round_id("svote-other")];
    for change in changes {
        let mut round = setup();
        change(&mut round);
        ids.push(round.round_id(CHAIN));
    }
    assert!(ids.iter().all(Option::is_some));
    for (at, id) in ids.iter().enumerate() {
        assert!(!ids[..at].contains(id));
    }
}

#[test]
fn a_root_that_is_not_a_field_element_has_no_round_id() {
    let changes: [fn(&mut RoundSetup); 3] = [
        |round| round.nullifier_imt_root = [0xFF; 32],
        |round| round.nc_root = [0xFF; 32],
        |round| round.address_list_root = [0xFF; 32],
    ];
    for change in changes {
        let mut round = setup();
        change(&mut round);
        assert_eq!(round.round_id(CHAIN), None);
    }
}
