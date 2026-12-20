CREATE TABLE company_setup_request (
    company_id VARCHAR(128) COLLATE "C" NOT NULL,
    request_id VARCHAR(36) COLLATE "C" NOT NULL,
    requester VARCHAR(64) COLLATE "C" NOT NULL,
    revision BIGINT NOT NULL,
    snapshot TEXT NOT NULL,
    PRIMARY KEY (company_id, request_id)
);
CREATE INDEX company_setup_request_requester ON company_setup_request(company_id, requester, request_id);
