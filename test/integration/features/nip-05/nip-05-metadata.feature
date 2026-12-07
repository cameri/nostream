Feature: NIP-05 admission and profile metadata

  Scenario: an unverified author is refused by the admission policy
    Given the relay enables NIP-05 verification
    And no NIP-05 verification is stored for the author
    When the author publishes a note
    Then the admission policy refuses it for NIP-05

  Scenario: a verified author is admitted
    Given the relay enables NIP-05 verification
    And the author has a current NIP-05 verification
    When the author publishes a note
    Then the admission policy admits it

  Scenario: a current profile saves its verification
    Given the relay enables NIP-05 verification
    And the NIP-05 lookup says the identifier is verified
    When the author publishes a profile with identifier "alice@example.com"
    Then the stored verification is verified for "alice@example.com"

  Scenario: a profile without an identifier removes the verification
    Given the relay enables NIP-05 verification
    And the author already has a stored verification
    When the author publishes a profile without an identifier
    Then the stored verification is removed
