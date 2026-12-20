use opensoft_open_profiler_vault::{Error, Generation, Publication};

#[test]
fn a_lost_acknowledgement_cannot_trigger_a_second_write() {
    let mut head = Generation::new(4, None);
    let write = Publication::new(4).unwrap();
    assert!(head.claim(&write).is_ok());
    let mut restored = Generation::new(head.number(), head.pending());
    assert_eq!(restored.claim(&write), Err(Error::Conflict));
    let rival = Publication::new(4).unwrap();
    assert_eq!(restored.claim(&rival), Err(Error::Conflict));
    assert_eq!(restored.accept(&rival), Err(Error::Conflict));
    restored.accept(&write).unwrap();
    assert_eq!(restored.number(), 5);
    assert_eq!(restored.claim(&rival), Err(Error::Conflict));
    assert_eq!(restored.accept(&write), Err(Error::Conflict));
}
