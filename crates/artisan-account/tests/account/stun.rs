use super::*;

const TRANSACTION: TransactionId = [
    0xb7, 0xe7, 0xa7, 0x01, 0xbc, 0x34, 0xd6, 0x86, 0xfa, 0x87, 0xdf, 0xae,
];

fn bytes(hex: &str) -> Vec<u8> {
    hex::decode(hex.split_whitespace().collect::<String>()).expect("test vector is hex")
}

fn rfc5769_ipv4_answer() -> Vec<u8> {
    bytes(
        "0101 003c 2112a442 b7e7a701 bc34d686 fa87dfae
         8022 000b 74657374 20766563 746f7220
         0020 0008 0001a147 e112a643
         0008 0014 2b91f599 fd9e90c3 8c7489f9 2af9ba53 f06be7d7
         8028 0004 c07d4c96",
    )
}

#[test]
fn reads_the_public_ipv4_mapping_from_the_rfc_5769_answer() {
    assert_eq!(
        mapped_address(&rfc5769_ipv4_answer(), &TRANSACTION),
        Ok("192.0.2.1:32853".parse().expect("socket parses"))
    );
}

#[test]
fn reads_the_public_ipv6_mapping_from_the_rfc_5769_answer() {
    let answer = bytes(
        "0101 0048 2112a442 b7e7a701 bc34d686 fa87dfae
         8022 000b 74657374 20766563 746f7220
         0020 0014 0002a147 0113a9fa a5d3f179 bc25f4b5 bed2b9d9
         0008 0014 a382954e 4be67bf1 1784c97c 8292c275 bfe3ed41
         8028 0004 c8fb0b4c",
    );
    assert_eq!(
        mapped_address(&answer, &TRANSACTION),
        Ok("[2001:db8:1234:5678:11:2233:4455:6677]:32853"
            .parse()
            .expect("socket parses"))
    );
}

#[test]
fn an_answer_to_another_transaction_is_not_ours() {
    let mut other = TRANSACTION;
    other[0] ^= 1;
    assert_eq!(
        mapped_address(&rfc5769_ipv4_answer(), &other),
        Err(StunDecodeError::OtherTransaction)
    );
}

#[test]
fn a_cut_off_answer_is_refused() {
    let answer = rfc5769_ipv4_answer();
    assert_eq!(
        mapped_address(&answer[..40], &TRANSACTION),
        Err(StunDecodeError::Truncated {
            declared: 60,
            present: 20
        })
    );
    assert_eq!(
        mapped_address(&answer[..8], &TRANSACTION),
        Err(StunDecodeError::Short { bytes: 8 })
    );
}

#[test]
fn the_request_round_trips_its_transaction() {
    let request = binding_request(&TRANSACTION);
    assert_eq!(request[..8], bytes("0001 0000 2112a442")[..]);
    assert_eq!(request[8..], TRANSACTION);
}
