Feature: NIP-62 insert race
  The database refuses an insert from a vanished author and makes the flag change wait for an insert in flight, so
  no event of an author survives their request to vanish.

  Scenario: An insert in flight makes the vanish wait, and the vanish then removes it
    Given an author with a stored account
    And an event of the author is being inserted in an open transaction
    When the author's flag change starts
    Then the flag change is still waiting
    When the insert commits
    And the flag change completes and the events of the author are deleted
    Then the author has no stored event except requests to vanish

  Scenario: Nothing of a vanished author is stored, except the request itself
    Given an author with a stored account
    And the author is flagged as vanished
    When the author's events are created, upserted and imported
    Then none of them is stored
    And a request to vanish of the author is stored
