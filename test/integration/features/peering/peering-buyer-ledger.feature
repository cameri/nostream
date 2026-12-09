@peering-buyer-ledger
Feature: Buyer invoice ledger

  Scenario: The ledger dedupes and budgets stop at their limit
    When the buyer ingests one invoice twice and reserves against a 1000 msat budget
    Then the ledger has one row with two sightings and the second reservation is refused

  Scenario: A duplicate hash from another peer is not another sighting
    When the buyer ingests one invoice and then the same hash from a different peer
    Then the ledger keeps the first peer's row with one sighting

  Scenario: Retention keeps a long budget window that has not ended
    When the retention sweep runs with an active long budget window
    Then the active window is kept and only ended windows are pruned

  Scenario: Budget windows keep the longest end and count in one grouped query
    When the buyer reserves a longer budget and then a shorter one and counts the window
    Then the budget keeps its annual end and the grouped counts are correct
