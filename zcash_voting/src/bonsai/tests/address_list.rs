use super::fixtures::{mainnet_round_list, round_list, MAINNET_LIST};
use crate::bonsai::{AddressListError, VerifiedAddressList, BONSAI_BALLOT_ZATOSHIS};

fn lines() -> Vec<String> {
    MAINNET_LIST
        .lines()
        .filter(|line| !line.starts_with('#'))
        .map(str::to_string)
        .collect()
}

fn verify(lines: &[String]) -> Result<VerifiedAddressList, AddressListError> {
    VerifiedAddressList::verify(lines.join("\n").as_bytes(), &mainnet_round_list())
}

fn refusal(lines: &[String]) -> AddressListError {
    verify(lines).expect_err("the list must be refused")
}

fn columns(line: &str) -> (String, u64, u64) {
    let mut columns = line.split(' ');
    (
        columns.next().unwrap().to_string(),
        columns.next().unwrap().parse().unwrap(),
        columns.next().unwrap().parse().unwrap(),
    )
}

#[test]
fn mainnet_list_matches_its_root_and_every_address_is_found() {
    let list = VerifiedAddressList::verify(MAINNET_LIST.as_bytes(), &mainnet_round_list()).unwrap();
    let mut positions = Vec::new();
    for line in lines() {
        let (commitment, ballots, _) = columns(&line);
        let commitment = hex::decode(commitment).unwrap().try_into().unwrap();
        let address = list.find(&commitment).unwrap();
        assert_eq!(address.commitment, commitment);
        assert_eq!(address.balance_ballots, ballots);
        positions.push(address.position);
    }
    positions.sort_unstable();
    assert_eq!(positions, (0..91).collect::<Vec<_>>());
}

#[test]
fn an_unlisted_address_is_not_eligible() {
    let list = verify(&lines()).unwrap();
    let mut commitment: [u8; 32] = hex::decode(columns(&lines()[7]).0)
        .unwrap()
        .try_into()
        .unwrap();
    commitment[31] ^= 1;
    assert_eq!(list.find(&commitment), None);
}

#[test]
fn line_order_comments_and_blank_lines_do_not_matter() {
    let mut reordered = lines();
    reordered.reverse();
    reordered.insert(3, "# note".to_string());
    reordered.insert(9, String::new());
    assert!(verify(&reordered).is_ok());
}

#[test]
fn a_missing_or_extra_address_is_refused() {
    let mut missing = lines();
    missing.pop();
    assert_eq!(
        refusal(&missing),
        AddressListError::WrongSize {
            expected: 91,
            actual: 90
        }
    );
    let mut extra = lines();
    extra.push(format!("{} 1 1000000", "11".repeat(32)));
    assert_eq!(
        refusal(&extra),
        AddressListError::WrongSize {
            expected: 91,
            actual: 92
        }
    );
}

#[test]
fn a_changed_address_or_balance_is_refused() {
    for index in [0, 45, 90] {
        let (commitment, ballots, zatoshis) = columns(&lines()[index]);
        let mut other_address = lines();
        other_address[index] = format!("{} {ballots} {zatoshis}", "11".repeat(32));
        assert_eq!(refusal(&other_address), AddressListError::WrongRoot);
        let mut other_balance = lines();
        other_balance[index] = format!(
            "{commitment} {} {}",
            ballots + 1,
            zatoshis + BONSAI_BALLOT_ZATOSHIS
        );
        assert_eq!(refusal(&other_balance), AddressListError::WrongRoot);
    }
}

#[test]
fn repeated_empty_and_oversized_entries_are_refused() {
    let mut repeated = lines();
    repeated[1] = repeated[0].clone();
    assert_eq!(refusal(&repeated), AddressListError::RepeatedAddress);
    let mut empty = lines();
    empty[1] = format!("{} 0 999999", "11".repeat(32));
    assert_eq!(refusal(&empty), AddressListError::ZeroBalance);
    let mut oversized = lines();
    let ballots = (1u64 << 30) + 1;
    oversized[1] = format!(
        "{} {ballots} {}",
        "11".repeat(32),
        ballots * BONSAI_BALLOT_ZATOSHIS
    );
    assert_eq!(refusal(&oversized), AddressListError::BalanceTooLarge);
}

#[test]
fn malformed_lines_are_refused_with_their_number() {
    let commitment = "11".repeat(32);
    for line in [
        "11 1 1000000".to_string(),
        format!("{commitment} 1"),
        format!("{commitment} 1 1000000 extra"),
        format!("{commitment} -1 1000000"),
        format!("{commitment} 99999999999999999999999 1"),
        format!("{}zz 1 1000000", "11".repeat(31)),
    ] {
        let mut malformed = lines();
        malformed[2] = line;
        assert_eq!(
            refusal(&malformed),
            AddressListError::MalformedLine { line: 3 }
        );
    }
    assert_eq!(
        VerifiedAddressList::verify(&[0xFF, 0xFE], &mainnet_round_list()).unwrap_err(),
        AddressListError::NotText
    );
}

#[test]
fn a_list_for_another_round_is_refused() {
    let mut root = mainnet_round_list().root();
    root[0] ^= 1;
    let round_list = round_list(root, 91);
    assert_eq!(
        VerifiedAddressList::verify(MAINNET_LIST.as_bytes(), &round_list).unwrap_err(),
        AddressListError::WrongRoot
    );
}

#[test]
fn reading_stops_once_the_list_is_longer_than_the_round_allows() {
    let round_list = round_list(mainnet_round_list().root(), 2);
    let too_long = format!("{}\nnever read", lines()[..3].join("\n"));
    assert_eq!(
        VerifiedAddressList::verify(too_long.as_bytes(), &round_list).unwrap_err(),
        AddressListError::WrongSize {
            expected: 2,
            actual: 3
        }
    );
}
