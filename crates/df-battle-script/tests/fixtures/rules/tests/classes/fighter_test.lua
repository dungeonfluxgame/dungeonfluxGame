-- The runner's own fixture: a test file in a subfolder, beside a helper that is not a test.
local helper = require("rules.tests.classes.helper")

t.test("a nested test file runs and can require its helper", function()
    t.eq(helper.answer, 42)
end)
