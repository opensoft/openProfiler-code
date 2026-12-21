CREATE TABLE company_access_state (
    company_id VARCHAR(128) CHARACTER SET ascii COLLATE ascii_bin PRIMARY KEY,
    snapshot MEDIUMTEXT NOT NULL
) ENGINE=InnoDB;

CREATE TABLE company_access_event (
    company_id VARCHAR(128) CHARACTER SET ascii COLLATE ascii_bin NOT NULL,
    operation_id VARCHAR(36) CHARACTER SET ascii COLLATE ascii_bin NOT NULL,
    sequence_no BIGINT NOT NULL,
    snapshot MEDIUMTEXT NOT NULL,
    PRIMARY KEY (company_id, operation_id),
    UNIQUE (company_id, sequence_no)
) ENGINE=InnoDB;
