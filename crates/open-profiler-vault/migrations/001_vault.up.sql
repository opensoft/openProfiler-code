CREATE TABLE IF NOT EXISTS op_vault_head (
    binding_key VARCHAR(64) PRIMARY KEY,
    config_ref VARCHAR(64) NOT NULL,
    generation BIGINT NOT NULL,
    version_ref VARCHAR(32) NOT NULL,
    pending VARCHAR(36) NOT NULL,
    CHECK (generation >= 0)
);
CREATE TABLE IF NOT EXISTS op_vault_write (
    binding_key VARCHAR(64) NOT NULL,
    operation_ref VARCHAR(36) NOT NULL,
    fingerprint VARCHAR(64) NOT NULL,
    predecessor BIGINT NOT NULL,
    fence VARCHAR(36) NOT NULL UNIQUE,
    version_ref VARCHAR(32),
    PRIMARY KEY (binding_key, operation_ref),
    UNIQUE (binding_key, predecessor),
    UNIQUE (binding_key, version_ref),
    FOREIGN KEY (binding_key) REFERENCES op_vault_head(binding_key)
);
CREATE TABLE IF NOT EXISTS op_vault_audit (
    correlation_ref VARCHAR(36) PRIMARY KEY,
    occurred_at BIGINT NOT NULL,
    actor_ref VARCHAR(64) NOT NULL,
    company_ref VARCHAR(64) NOT NULL,
    binding_key VARCHAR(64) NOT NULL,
    operation_ref VARCHAR(36) NOT NULL,
    action_name VARCHAR(24) NOT NULL,
    disposition VARCHAR(32) NOT NULL,
    version_ref VARCHAR(32) NOT NULL
);
CREATE TABLE IF NOT EXISTS op_vault_use (
 binding_key VARCHAR(64) NOT NULL,
 operation_ref VARCHAR(36) NOT NULL,
 version_ref VARCHAR(32) NOT NULL,
 PRIMARY KEY(binding_key,operation_ref)
);
