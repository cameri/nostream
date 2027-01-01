Feature: NIP-05 verification over TLS

  Scenario: a name that points at the author is verified
    When the relay verifies "alice@nip05.test" for the pubkey the name points at
    Then the NIP-05 outcome is "verified"
    And "nip05.test" received 1 request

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

  Scenario: pin sends the lookup through the proxy to the address it resolved
    Given nip05.proxy is "pin"
    And a CONNECT proxy that accepts every tunnel is set as HTTPS_PROXY
    When the relay verifies "alice@nip05.test" for the pubkey the name points at
    Then the NIP-05 outcome is "verified"
    And the proxy was asked for a tunnel to "nip05.test" by its address only

  Scenario Outline: pin reports an error when the proxy <behaviour>
    Given nip05.proxy is "pin"
    And a CONNECT proxy that <behaviour> is set as HTTPS_PROXY
    When the relay verifies "alice@nip05.test" for the pubkey the name points at
    Then the NIP-05 outcome is "error"
    And the NIP-05 error names the proxy
    And the proxy was asked for a tunnel to "nip05.test" by its address only
    And no request reached a NIP-05 host

    Examples:
      | behaviour                    |
      | answers 403 Forbidden        |
      | answers 502 Bad Gateway      |
      | closes the connection        |

  Scenario: pin reports an error when the proxy cannot be reached
    Given nip05.proxy is "pin"
    And HTTPS_PROXY points at a port nothing listens on
    When the relay verifies "alice@nip05.test" for the pubkey the name points at
    Then the NIP-05 outcome is "error"
    And the NIP-05 error names the proxy
    And no request reached a NIP-05 host

  Scenario: pin follows a redirect to another host through the proxy
    Given nip05.proxy is "pin"
    And a CONNECT proxy that accepts every tunnel is set as HTTPS_PROXY
    When the relay verifies "redirect@nip05.test" for the pubkey the name points at
    Then the NIP-05 outcome is "verified"
    And the proxy was asked for tunnels to "nip05.test" and "other.test" by their addresses only

  Scenario: pin refuses a host that resolves into a blocked range
    Given nip05.proxy is "pin"
    And a CONNECT proxy that accepts every tunnel is set as HTTPS_PROXY
    When the relay verifies "alice@blocked.test" for the pubkey the name points at
    Then the NIP-05 outcome is "error"
    And the proxy was not asked for any tunnel

  Scenario: pin reports an error when the certificate is for another name
    Given nip05.proxy is "pin"
    And a CONNECT proxy that accepts every tunnel is set as HTTPS_PROXY
    When the relay verifies "alice@wrong-cert.test" for the pubkey the name points at
    Then the NIP-05 outcome is "error"
    And the NIP-05 error is about the certificate not matching the name
    And the proxy was asked for a tunnel to "wrong-cert.test" by its address only

  Scenario: a direct connection reports an error when the certificate is for another name
    Given nip05.proxy is not set
    And HTTPS_PROXY is not set
    When the relay verifies "alice@wrong-cert.test" for the pubkey the name points at
    Then the NIP-05 outcome is "error"
    And the NIP-05 error is about the certificate not matching the name

  Scenario: a failed re-check through the proxy is stored as a failure
    Given nip05.proxy is "pin"
    And a CONNECT proxy that answers 403 Forbidden is set as HTTPS_PROXY
    And an unverified record for "alice@nip05.test" with 0 failures is stored
    When the admin asks for a new check of that record
    Then the admin list shows that record as not verified with 1 failure
    And no request reached a NIP-05 host

  Scenario: a successful re-check through the proxy is stored as verified
    Given nip05.proxy is "pin"
    And a CONNECT proxy that accepts every tunnel is set as HTTPS_PROXY
    And an unverified record for "alice@nip05.test" with 2 failures is stored
    When the admin asks for a new check of that record
    Then the admin list shows that record as verified with 0 failures
