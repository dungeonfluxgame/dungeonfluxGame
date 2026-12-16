-- Hot-reloadable clue & journal deduplication / bridging policy.
-- Pure Lua 5.4, sandbox-safe (no io/os/debug). Edits take effect live with zero Rust recompile.

local M = {}

--- Return the active clue normalization, deduplication, and lead-bridging policy.
---
--- @return table `{ max_clue_chars, dedup_token_overlap_ratio, keep_distinct_documents_separate, bridge_open_clues_to_leads, multi_hop_via_prefix }`
function M.clue_policy()
    return {
        max_clue_chars = 480,
        dedup_token_overlap_ratio = 0.75,
        keep_distinct_documents_separate = true,
        bridge_open_clues_to_leads = true,
        multi_hop_via_prefix = "Via ",
    }
end

return M
