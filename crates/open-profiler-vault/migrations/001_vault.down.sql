-- Disposable fixtures only. Production rollback disables the routes and retains the journal.
DROP TABLE op_vault_use;
DROP TABLE op_vault_audit;
DROP TABLE op_vault_write;
DROP TABLE op_vault_head;
