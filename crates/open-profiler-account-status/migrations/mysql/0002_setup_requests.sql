CREATE TABLE company_setup_request (
    company_id VARCHAR(128) CHARACTER SET ascii COLLATE ascii_bin NOT NULL,
    request_id VARCHAR(36) CHARACTER SET ascii COLLATE ascii_bin NOT NULL,
    requester VARCHAR(64) CHARACTER SET ascii COLLATE ascii_bin NOT NULL,
    revision BIGINT NOT NULL,
    snapshot MEDIUMTEXT NOT NULL,
    PRIMARY KEY (company_id, request_id),
    INDEX company_setup_request_requester (company_id, requester, request_id)
) ENGINE=InnoDB;
