@demo
Feature: Demo sign-in and search

  Background:
    Given a clean space of 1280 by 800

  @smoke
  Scenario Outline: Sign in as <email>
    Given the fixture app at "/login"
    When I fill "Email" with "<email>"
    And I fill "Password" with secret "PASSWORD"
    And I click the button "Sign in"
    Then I see "Welcome"
    And the URL contains "/welcome"
    And I capture evidence

    Examples:
      | email          |
      | a@example.test |
      | b@example.test |

  Scenario: Search and read results
    Given I navigate to "/search"
    When I fill "Query" with "refs"
    And I press Enter
    Then I see "Snapshot and refs"

  Scenario: Console errors are allowlisted
    Given the fixture app at "/console"
    When I wait 200 ms
    Then there are no unexpected JavaScript errors

  @skip
  Scenario: Excluded by tag
    Given this step does not exist
