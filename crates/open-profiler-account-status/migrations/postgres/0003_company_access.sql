CREATE TABLE company_access_state (
    company_id VARCHAR(128) COLLATE "C" PRIMARY KEY,
    snapshot TEXT NOT NULL
);

CREATE TABLE company_access_event (
    company_id VARCHAR(128) COLLATE "C" NOT NULL,
    operation_id VARCHAR(36) COLLATE "C" NOT NULL,
    sequence_no BIGINT NOT NULL,
    snapshot TEXT NOT NULL,
    PRIMARY KEY (company_id, operation_id),
    UNIQUE (company_id, sequence_no)
);
