Feature: NIP-05 verification over TLS

  Scenario: a name that points at the author is verified
    When the relay verifies "alice@nip05.test" for the pubkey the name points at
    Then the NIP-05 outcome is "verified"

  Scenario: a name that points at someone else is a mismatch
    When the relay verifies "bob@nip05.test" for a pubkey the name does not point at
    Then the NIP-05 outcome is "mismatch"

  Scenario: a proxy is ignored when nip05.proxy is not set
    Given nip05.proxy is not set
    And a CONNECT proxy that accepts every tunnel is set as HTTPS_PROXY
    When the relay verifies "alice@nip05.test" for the pubkey the name points at
    Then the NIP-05 outcome is "verified"
    And the proxy was not asked for any tunnel

  Scenario: a proxy is ignored when nip05.proxy is disabled
    Given nip05.proxy is "disabled"
    And a CONNECT proxy that accepts every tunnel is set as HTTPS_PROXY
    When the relay verifies "alice@nip05.test" for the pubkey the name points at
    Then the NIP-05 outcome is "verified"
    And the proxy was not asked for any tunnel

  Scenario: pin without HTTPS_PROXY connects directly
    Given nip05.proxy is "pin"
    And HTTPS_PROXY is not set
    When the relay verifies "alice@nip05.test" for the pubkey the name points at
    Then the NIP-05 outcome is "verified"
