-- SPDX-License-Identifier: AGPL-3.0-only
--
-- Currencies (#59): every tenant gets the ISO 4217 currencies, and the ledger's postings may only
-- name a currency their tenant has.
--
-- - `iso_currencies` holds ISO 4217 List One's currencies that carry amounts, one row per
--   numeric code, generated from the ledger kernel's `CURRENCIES` (the 13 codes ISO gives no minor
--   units, such as gold and SDR, are left out: they can't hold an amount).
--   `crates/erpcraft-core/tests/currencies.rs` fails if the rows between the markers ever differ
--   from the kernel's table, so there is one source of truth.
-- - A new tenant gets a `currency` row for each, enabled; existing tenants get any they lack.
--   A row an existing tenant made itself must be ISO's exactly, or the migration stops and says
--   which (see the check before the seeding below).
--   The application role may only rename a currency, set its symbol and enable or disable it:
--   the code, numeric code and minor units are ISO's, and changing the minor units would change
--   what every stored amount means. It no longer inserts or deletes currencies either (#58 let it).
--   The table has no currency of a tenant's own, since every numeric code is ISO's.
-- - The ledger's `currency` stays `smallint` (1 to 999, every ISO numeric code; the kernel's u16
--   is converted with a range check at the edge) and now references `currency (tenant_id,
--   numeric_code)`, which gains the same range check.
-- - Owned by `erpcraft_owner`, like everything else (`20261210100000_ledger_roles.sql`).

SELECT set_config('search_path', format('%I, pg_catalog', current_schema()), true);
SET LOCAL ROLE erpcraft_owner;

CREATE TABLE iso_currencies (
    numeric_code  smallint     PRIMARY KEY CHECK (numeric_code BETWEEN 1 AND 999),
    code          varchar(3)   NOT NULL UNIQUE,
    currency_name varchar(140) NOT NULL,
    minor_units   smallint     NOT NULL CHECK (minor_units BETWEEN 0 AND 4)
);

-- BEGIN generated from erpcraft_ledger_kernel::CURRENCIES
INSERT INTO iso_currencies (numeric_code, code, currency_name, minor_units) VALUES
    (8, 'ALL', 'Lek', 2),
    (12, 'DZD', 'Algerian Dinar', 2),
    (32, 'ARS', 'Argentine Peso', 2),
    (36, 'AUD', 'Australian Dollar', 2),
    (44, 'BSD', 'Bahamian Dollar', 2),
    (48, 'BHD', 'Bahraini Dinar', 3),
    (50, 'BDT', 'Taka', 2),
    (51, 'AMD', 'Armenian Dram', 2),
    (52, 'BBD', 'Barbados Dollar', 2),
    (60, 'BMD', 'Bermudian Dollar', 2),
    (64, 'BTN', 'Ngultrum', 2),
    (68, 'BOB', 'Boliviano', 2),
    (72, 'BWP', 'Pula', 2),
    (84, 'BZD', 'Belize Dollar', 2),
    (90, 'SBD', 'Solomon Islands Dollar', 2),
    (96, 'BND', 'Brunei Dollar', 2),
    (104, 'MMK', 'Kyat', 2),
    (108, 'BIF', 'Burundi Franc', 0),
    (116, 'KHR', 'Riel', 2),
    (124, 'CAD', 'Canadian Dollar', 2),
    (132, 'CVE', 'Cabo Verde Escudo', 2),
    (136, 'KYD', 'Cayman Islands Dollar', 2),
    (144, 'LKR', 'Sri Lanka Rupee', 2),
    (152, 'CLP', 'Chilean Peso', 0),
    (156, 'CNY', 'Yuan Renminbi', 2),
    (170, 'COP', 'Colombian Peso', 2),
    (174, 'KMF', 'Comorian Franc', 0),
    (188, 'CRC', 'Costa Rican Colon', 2),
    (192, 'CUP', 'Cuban Peso', 2),
    (203, 'CZK', 'Czech Koruna', 2),
    (208, 'DKK', 'Danish Krone', 2),
    (214, 'DOP', 'Dominican Peso', 2),
    (222, 'SVC', 'El Salvador Colon', 2),
    (230, 'ETB', 'Ethiopian Birr', 2),
    (232, 'ERN', 'Nakfa', 2),
    (238, 'FKP', 'Falkland Islands Pound', 2),
    (242, 'FJD', 'Fiji Dollar', 2),
    (262, 'DJF', 'Djibouti Franc', 0),
    (270, 'GMD', 'Dalasi', 2),
    (292, 'GIP', 'Gibraltar Pound', 2),
    (320, 'GTQ', 'Quetzal', 2),
    (324, 'GNF', 'Guinean Franc', 0),
    (328, 'GYD', 'Guyana Dollar', 2),
    (332, 'HTG', 'Gourde', 2),
    (340, 'HNL', 'Lempira', 2),
    (344, 'HKD', 'Hong Kong Dollar', 2),
    (348, 'HUF', 'Forint', 2),
    (352, 'ISK', 'Iceland Krona', 0),
    (356, 'INR', 'Indian Rupee', 2),
    (360, 'IDR', 'Rupiah', 2),
    (364, 'IRR', 'Iranian Rial', 2),
    (368, 'IQD', 'Iraqi Dinar', 3),
    (376, 'ILS', 'New Israeli Sheqel', 2),
    (388, 'JMD', 'Jamaican Dollar', 2),
    (392, 'JPY', 'Yen', 0),
    (396, 'XAD', 'Arab Accounting Dinar', 2),
    (398, 'KZT', 'Tenge', 2),
    (400, 'JOD', 'Jordanian Dinar', 3),
    (404, 'KES', 'Kenyan Shilling', 2),
    (408, 'KPW', 'North Korean Won', 2),
    (410, 'KRW', 'Won', 0),
    (414, 'KWD', 'Kuwaiti Dinar', 3),
    (417, 'KGS', 'Som', 2),
    (418, 'LAK', 'Lao Kip', 2),
    (422, 'LBP', 'Lebanese Pound', 2),
    (426, 'LSL', 'Loti', 2),
    (430, 'LRD', 'Liberian Dollar', 2),
    (434, 'LYD', 'Libyan Dinar', 3),
    (446, 'MOP', 'Pataca', 2),
    (454, 'MWK', 'Malawi Kwacha', 2),
    (458, 'MYR', 'Malaysian Ringgit', 2),
    (462, 'MVR', 'Rufiyaa', 2),
    (480, 'MUR', 'Mauritius Rupee', 2),
    (484, 'MXN', 'Mexican Peso', 2),
    (496, 'MNT', 'Tugrik', 2),
    (498, 'MDL', 'Moldovan Leu', 2),
    (504, 'MAD', 'Moroccan Dirham', 2),
    (512, 'OMR', 'Rial Omani', 3),
    (516, 'NAD', 'Namibia Dollar', 2),
    (524, 'NPR', 'Nepalese Rupee', 2),
    (532, 'XCG', 'Caribbean Guilder', 2),
    (533, 'AWG', 'Aruban Florin', 2),
    (548, 'VUV', 'Vatu', 0),
    (554, 'NZD', 'New Zealand Dollar', 2),
    (558, 'NIO', 'Cordoba Oro', 2),
    (566, 'NGN', 'Naira', 2),
    (578, 'NOK', 'Norwegian Krone', 2),
    (586, 'PKR', 'Pakistan Rupee', 2),
    (590, 'PAB', 'Balboa', 2),
    (598, 'PGK', 'Kina', 2),
    (600, 'PYG', 'Guarani', 0),
    (604, 'PEN', 'Sol', 2),
    (608, 'PHP', 'Philippine Peso', 2),
    (634, 'QAR', 'Qatari Rial', 2),
    (643, 'RUB', 'Russian Ruble', 2),
    (646, 'RWF', 'Rwanda Franc', 0),
    (654, 'SHP', 'Saint Helena Pound', 2),
    (682, 'SAR', 'Saudi Riyal', 2),
    (690, 'SCR', 'Seychelles Rupee', 2),
    (702, 'SGD', 'Singapore Dollar', 2),
    (704, 'VND', 'Dong', 0),
    (706, 'SOS', 'Somali Shilling', 2),
    (710, 'ZAR', 'Rand', 2),
    (728, 'SSP', 'South Sudanese Pound', 2),
    (748, 'SZL', 'Lilangeni', 2),
    (752, 'SEK', 'Swedish Krona', 2),
    (756, 'CHF', 'Swiss Franc', 2),
    (760, 'SYP', 'Syrian Pound', 2),
    (764, 'THB', 'Baht', 2),
    (776, 'TOP', 'Pa''anga', 2),
    (780, 'TTD', 'Trinidad and Tobago Dollar', 2),
    (784, 'AED', 'UAE Dirham', 2),
    (788, 'TND', 'Tunisian Dinar', 3),
    (800, 'UGX', 'Uganda Shilling', 0),
    (807, 'MKD', 'Denar', 2),
    (818, 'EGP', 'Egyptian Pound', 2),
    (826, 'GBP', 'Pound Sterling', 2),
    (834, 'TZS', 'Tanzanian Shilling', 2),
    (840, 'USD', 'US Dollar', 2),
    (858, 'UYU', 'Peso Uruguayo', 2),
    (860, 'UZS', 'Uzbekistan Sum', 2),
    (882, 'WST', 'Tala', 2),
    (886, 'YER', 'Yemeni Rial', 2),
    (901, 'TWD', 'New Taiwan Dollar', 2),
    (924, 'ZWG', 'Zimbabwe Gold', 2),
    (925, 'SLE', 'Leone', 2),
    (926, 'VED', 'Bolívar Soberano', 2),
    (927, 'UYW', 'Unidad Previsional', 4),
    (928, 'VES', 'Bolívar Soberano', 2),
    (929, 'MRU', 'Ouguiya', 2),
    (930, 'STN', 'Dobra', 2),
    (933, 'BYN', 'Belarusian Ruble', 2),
    (934, 'TMT', 'Turkmenistan New Manat', 2),
    (936, 'GHS', 'Ghana Cedi', 2),
    (938, 'SDG', 'Sudanese Pound', 2),
    (940, 'UYI', 'Uruguay Peso en Unidades Indexadas (UI)', 0),
    (941, 'RSD', 'Serbian Dinar', 2),
    (943, 'MZN', 'Mozambique Metical', 2),
    (944, 'AZN', 'Azerbaijan Manat', 2),
    (946, 'RON', 'Romanian Leu', 2),
    (947, 'CHE', 'WIR Euro', 2),
    (948, 'CHW', 'WIR Franc', 2),
    (949, 'TRY', 'Turkish Lira', 2),
    (950, 'XAF', 'CFA Franc BEAC', 0),
    (951, 'XCD', 'East Caribbean Dollar', 2),
    (952, 'XOF', 'CFA Franc BCEAO', 0),
    (953, 'XPF', 'CFP Franc', 0),
    (967, 'ZMW', 'Zambian Kwacha', 2),
    (968, 'SRD', 'Surinam Dollar', 2),
    (969, 'MGA', 'Malagasy Ariary', 2),
    (970, 'COU', 'Unidad de Valor Real', 2),
    (971, 'AFN', 'Afghani', 2),
    (972, 'TJS', 'Somoni', 2),
    (973, 'AOA', 'Kwanza', 2),
    (976, 'CDF', 'Congolese Franc', 2),
    (977, 'BAM', 'Convertible Mark', 2),
    (978, 'EUR', 'Euro', 2),
    (979, 'MXV', 'Mexican Unidad de Inversion (UDI)', 2),
    (980, 'UAH', 'Hryvnia', 2),
    (981, 'GEL', 'Lari', 2),
    (984, 'BOV', 'Mvdol', 2),
    (985, 'PLN', 'Zloty', 2),
    (986, 'BRL', 'Brazilian Real', 2),
    (990, 'CLF', 'Unidad de Fomento', 4),
    (997, 'USN', 'US Dollar (Next day)', 2);
-- END generated

ALTER TABLE currency
    ADD CONSTRAINT currency_numeric_code_iso CHECK (numeric_code BETWEEN 1 AND 999);

-- Gives tenant `tenant` every ISO currency it lacks.
CREATE FUNCTION tenant_add_iso_currencies(tenant bigint) RETURNS void
    LANGUAGE sql
    SECURITY DEFINER
    AS $$
        INSERT INTO currency (tenant_id, name, code, numeric_code, currency_name, minor_units)
        SELECT tenant, i.code, i.code, i.numeric_code, i.currency_name, i.minor_units
          FROM iso_currencies AS i
         WHERE NOT EXISTS (
                   SELECT FROM currency AS c
                    WHERE c.tenant_id = tenant AND c.numeric_code = i.numeric_code
               )
    $$;

CREATE FUNCTION tenants_add_iso_currencies() RETURNS trigger
    LANGUAGE plpgsql
    SECURITY DEFINER
    AS $$
    BEGIN
        PERFORM tenant_add_iso_currencies(NEW.id);
        RETURN NULL;
    END
    $$;

-- SECURITY DEFINER functions run as their owner with a search path pinned to this schema, then
-- pg_temp last, so no session's objects can stand in for these tables
-- (`20261210090000_ledger_balance_once_per_journal.sql` explains why).
DO $$
BEGIN
    EXECUTE format(
        'ALTER FUNCTION %1$I.tenant_add_iso_currencies(bigint) SET search_path = pg_catalog, %1$I, pg_temp',
        current_schema());
    EXECUTE format(
        'ALTER FUNCTION %1$I.tenants_add_iso_currencies() SET search_path = pg_catalog, %1$I, pg_temp',
        current_schema());
END
$$;
REVOKE EXECUTE ON FUNCTION tenant_add_iso_currencies(bigint), tenants_add_iso_currencies()
    FROM PUBLIC;

CREATE TRIGGER tenants_add_iso_currencies
    AFTER INSERT ON tenants
    FOR EACH ROW EXECUTE FUNCTION tenants_add_iso_currencies();

-- #58 let the application insert currencies, so a tenant may hold rows that are not ISO's.
-- From here on the application can no longer correct them, the ledger references them, and
-- `erpcraft-core` takes a currency's scale from its numeric code alone. So every existing row
-- must be an ISO currency exactly (numeric code, code and minor units together), and none may be
-- named after another currency's code, which would keep that currency from being added. Nothing
-- is rewritten here: minor units say what stored amounts mean, so a person decides.
DO $$
DECLARE
    odd record;
BEGIN
    SELECT c.tenant_id, c.id, c.name, c.code, c.numeric_code, c.minor_units INTO odd
      FROM currency AS c
     WHERE NOT EXISTS (SELECT FROM iso_currencies AS i
                        WHERE i.numeric_code = c.numeric_code
                          AND i.code = c.code
                          AND i.minor_units = c.minor_units)
        OR EXISTS (SELECT FROM iso_currencies AS i
                    WHERE i.code = c.name AND i.numeric_code <> c.numeric_code)
     ORDER BY c.tenant_id, c.id
     LIMIT 1;
    IF FOUND THEN
        RAISE EXCEPTION
            'tenant % has currency row % (name %, code %, numeric code %, % minor units) that is not the ISO 4217 currency it claims to be',
            odd.tenant_id, odd.id, odd.name, odd.code, odd.numeric_code, odd.minor_units
            USING HINT = 'Compare it with iso_currencies in this migration. As erpcraft_owner, '
                'correct its code, numeric code or name, or, if its minor units differ and '
                'amounts are stored in it, convert those amounts first; then migrate again.';
    END IF;
END
$$;

SELECT tenant_add_iso_currencies(id) FROM tenants;

-- Postings already in a currency their tenant lacks can't take the key below; say which.
DO $$
DECLARE
    missing record;
BEGIN
    SELECT p.tenant_id, p.currency INTO missing
      FROM ledger_postings AS p
     WHERE NOT EXISTS (SELECT FROM currency AS c
                        WHERE c.tenant_id = p.tenant_id AND c.numeric_code = p.currency)
     LIMIT 1;
    IF FOUND THEN
        RAISE EXCEPTION 'tenant % has postings in currency %, which it does not have',
            missing.tenant_id, missing.currency
            USING HINT = 'Ledger rows are never deleted: add that currency to the tenant first.';
    END IF;
END
$$;

ALTER TABLE ledger_postings
    ADD CONSTRAINT ledger_postings_currency_fkey
    FOREIGN KEY (tenant_id, currency) REFERENCES currency (tenant_id, numeric_code);

REVOKE ALL ON iso_currencies FROM erpcraft_app, PUBLIC;
GRANT SELECT ON iso_currencies TO erpcraft_app;
REVOKE INSERT, UPDATE, DELETE ON currency FROM erpcraft_app;
GRANT UPDATE (name, currency_name, symbol, enabled, modified_at) ON currency TO erpcraft_app;

RESET ROLE;
