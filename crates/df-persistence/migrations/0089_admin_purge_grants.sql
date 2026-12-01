-- Admin controls phase B: purging a closed account's data removes its suspension rows and its
-- sign-up review, and erasing or expiring a suspension record removes the reviews it raised, so
-- the account service role deletes from both tables (0087 and 0088 granted no DELETE).
GRANT DELETE ON accounts.account_suspension, accounts.signup_review TO df_accounts;
