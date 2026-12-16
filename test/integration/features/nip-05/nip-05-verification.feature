Feature: NIP-05 verification over TLS

  Scenario: a name that points at the author is verified
    When the relay verifies "alice@nip05.test" for the pubkey the name points at
    Then the NIP-05 outcome is "verified"

  Scenario: a name that points at someone else is a mismatch
    When the relay verifies "bob@nip05.test" for a pubkey the name does not point at
    Then the NIP-05 outcome is "mismatch"
