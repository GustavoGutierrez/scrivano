@demo
Feature: Typed steps, tables and assertions (spec 025)

  Background:
    Given a clean space of 1280 by 800

  Scenario: Wizard with select, checkbox and a late button
    Given the fixture app at "/wizard"
    Then the title is "Wizard"
    And I see the heading "Wizard"
    When I fill the form:
      | field     | value     |
      | Full name | Ana Pérez |
    And I select "Mexico" in "Country"
    And I click the button "Next"
    And I wait for the button "Submit"
    And I check "Accept terms"
    Then the checkbox "Accept terms" is checked
    When I click the button "Submit"
    Then I see "Done: mx"
    And I do not see "Terms required"

  Scenario: Sign in with a secret from a table
    Given the fixture app at "/login"
    When I fill the form:
      | field    | secret   |
      | Password | PASSWORD |
    And I fill "Email" with "a@example.test"
    Then the field "Email" has value "a@example.test"
    And I run the plan:
      ```json
      {"steps": [
        {"op": "expect", "assert": {"kind": "title", "title": "Login", "match": "equals"}},
        {"op": "press", "key": "Tab"}
      ]}
      ```
    When I click the button "Sign in"
    Then the URL is "/welcome"
    And I see "Signed in as a@example.test"
