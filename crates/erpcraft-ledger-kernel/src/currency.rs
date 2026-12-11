// SPDX-License-Identifier: AGPL-3.0-only
//! ISO 4217 currencies and their minor units: how many decimal places one unit of the currency
//! has (USD 2, JPY 0, BHD 3). Amounts everywhere in ERPCraft are integers in these minor units.
//!
//! The table is ISO 4217 List One as published by SIX, the maintenance agency, on 2026-09-17
//! (`list-one.xml`), one row per numeric code. Funds and special codes are included; those ISO
//! marks "N.A." (gold, SDR, testing, no currency) have no minor units and cannot hold an amount.

/// One ISO 4217 currency.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Currency {
    /// The numeric code, as `Posting::currency` carries it (840 is USD).
    pub numeric: u16,
    /// The alphabetic code (`"USD"`).
    pub alpha: &'static str,
    /// Decimal places of one unit, or `None` where ISO gives none ("N.A.").
    pub minor_units: Option<u8>,
}

/// Why a currency's minor units are not available.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CurrencyError {
    /// No current ISO 4217 currency has this numeric code.
    Unknown {
        /// The code asked for.
        numeric: u16,
    },
    /// ISO 4217 gives this code no minor units (a metal, SDR, a testing or no-currency code).
    NoMinorUnits {
        /// The code asked for.
        numeric: u16,
    },
}

/// ISO 4217 List One (2026-09-17), sorted by numeric code.
#[rustfmt::skip]
pub const CURRENCIES: &[Currency] = &[
    Currency { numeric: 8, alpha: "ALL", minor_units: Some(2) }, // Lek
    Currency { numeric: 12, alpha: "DZD", minor_units: Some(2) }, // Algerian Dinar
    Currency { numeric: 32, alpha: "ARS", minor_units: Some(2) }, // Argentine Peso
    Currency { numeric: 36, alpha: "AUD", minor_units: Some(2) }, // Australian Dollar
    Currency { numeric: 44, alpha: "BSD", minor_units: Some(2) }, // Bahamian Dollar
    Currency { numeric: 48, alpha: "BHD", minor_units: Some(3) }, // Bahraini Dinar
    Currency { numeric: 50, alpha: "BDT", minor_units: Some(2) }, // Taka
    Currency { numeric: 51, alpha: "AMD", minor_units: Some(2) }, // Armenian Dram
    Currency { numeric: 52, alpha: "BBD", minor_units: Some(2) }, // Barbados Dollar
    Currency { numeric: 60, alpha: "BMD", minor_units: Some(2) }, // Bermudian Dollar
    Currency { numeric: 64, alpha: "BTN", minor_units: Some(2) }, // Ngultrum
    Currency { numeric: 68, alpha: "BOB", minor_units: Some(2) }, // Boliviano
    Currency { numeric: 72, alpha: "BWP", minor_units: Some(2) }, // Pula
    Currency { numeric: 84, alpha: "BZD", minor_units: Some(2) }, // Belize Dollar
    Currency { numeric: 90, alpha: "SBD", minor_units: Some(2) }, // Solomon Islands Dollar
    Currency { numeric: 96, alpha: "BND", minor_units: Some(2) }, // Brunei Dollar
    Currency { numeric: 104, alpha: "MMK", minor_units: Some(2) }, // Kyat
    Currency { numeric: 108, alpha: "BIF", minor_units: Some(0) }, // Burundi Franc
    Currency { numeric: 116, alpha: "KHR", minor_units: Some(2) }, // Riel
    Currency { numeric: 124, alpha: "CAD", minor_units: Some(2) }, // Canadian Dollar
    Currency { numeric: 132, alpha: "CVE", minor_units: Some(2) }, // Cabo Verde Escudo
    Currency { numeric: 136, alpha: "KYD", minor_units: Some(2) }, // Cayman Islands Dollar
    Currency { numeric: 144, alpha: "LKR", minor_units: Some(2) }, // Sri Lanka Rupee
    Currency { numeric: 152, alpha: "CLP", minor_units: Some(0) }, // Chilean Peso
    Currency { numeric: 156, alpha: "CNY", minor_units: Some(2) }, // Yuan Renminbi
    Currency { numeric: 170, alpha: "COP", minor_units: Some(2) }, // Colombian Peso
    Currency { numeric: 174, alpha: "KMF", minor_units: Some(0) }, // Comorian Franc
    Currency { numeric: 188, alpha: "CRC", minor_units: Some(2) }, // Costa Rican Colon
    Currency { numeric: 192, alpha: "CUP", minor_units: Some(2) }, // Cuban Peso
    Currency { numeric: 203, alpha: "CZK", minor_units: Some(2) }, // Czech Koruna
    Currency { numeric: 208, alpha: "DKK", minor_units: Some(2) }, // Danish Krone
    Currency { numeric: 214, alpha: "DOP", minor_units: Some(2) }, // Dominican Peso
    Currency { numeric: 222, alpha: "SVC", minor_units: Some(2) }, // El Salvador Colon
    Currency { numeric: 230, alpha: "ETB", minor_units: Some(2) }, // Ethiopian Birr
    Currency { numeric: 232, alpha: "ERN", minor_units: Some(2) }, // Nakfa
    Currency { numeric: 238, alpha: "FKP", minor_units: Some(2) }, // Falkland Islands Pound
    Currency { numeric: 242, alpha: "FJD", minor_units: Some(2) }, // Fiji Dollar
    Currency { numeric: 262, alpha: "DJF", minor_units: Some(0) }, // Djibouti Franc
    Currency { numeric: 270, alpha: "GMD", minor_units: Some(2) }, // Dalasi
    Currency { numeric: 292, alpha: "GIP", minor_units: Some(2) }, // Gibraltar Pound
    Currency { numeric: 320, alpha: "GTQ", minor_units: Some(2) }, // Quetzal
    Currency { numeric: 324, alpha: "GNF", minor_units: Some(0) }, // Guinean Franc
    Currency { numeric: 328, alpha: "GYD", minor_units: Some(2) }, // Guyana Dollar
    Currency { numeric: 332, alpha: "HTG", minor_units: Some(2) }, // Gourde
    Currency { numeric: 340, alpha: "HNL", minor_units: Some(2) }, // Lempira
    Currency { numeric: 344, alpha: "HKD", minor_units: Some(2) }, // Hong Kong Dollar
    Currency { numeric: 348, alpha: "HUF", minor_units: Some(2) }, // Forint
    Currency { numeric: 352, alpha: "ISK", minor_units: Some(0) }, // Iceland Krona
    Currency { numeric: 356, alpha: "INR", minor_units: Some(2) }, // Indian Rupee
    Currency { numeric: 360, alpha: "IDR", minor_units: Some(2) }, // Rupiah
    Currency { numeric: 364, alpha: "IRR", minor_units: Some(2) }, // Iranian Rial
    Currency { numeric: 368, alpha: "IQD", minor_units: Some(3) }, // Iraqi Dinar
    Currency { numeric: 376, alpha: "ILS", minor_units: Some(2) }, // New Israeli Sheqel
    Currency { numeric: 388, alpha: "JMD", minor_units: Some(2) }, // Jamaican Dollar
    Currency { numeric: 392, alpha: "JPY", minor_units: Some(0) }, // Yen
    Currency { numeric: 396, alpha: "XAD", minor_units: Some(2) }, // Arab Accounting Dinar
    Currency { numeric: 398, alpha: "KZT", minor_units: Some(2) }, // Tenge
    Currency { numeric: 400, alpha: "JOD", minor_units: Some(3) }, // Jordanian Dinar
    Currency { numeric: 404, alpha: "KES", minor_units: Some(2) }, // Kenyan Shilling
    Currency { numeric: 408, alpha: "KPW", minor_units: Some(2) }, // North Korean Won
    Currency { numeric: 410, alpha: "KRW", minor_units: Some(0) }, // Won
    Currency { numeric: 414, alpha: "KWD", minor_units: Some(3) }, // Kuwaiti Dinar
    Currency { numeric: 417, alpha: "KGS", minor_units: Some(2) }, // Som
    Currency { numeric: 418, alpha: "LAK", minor_units: Some(2) }, // Lao Kip
    Currency { numeric: 422, alpha: "LBP", minor_units: Some(2) }, // Lebanese Pound
    Currency { numeric: 426, alpha: "LSL", minor_units: Some(2) }, // Loti
    Currency { numeric: 430, alpha: "LRD", minor_units: Some(2) }, // Liberian Dollar
    Currency { numeric: 434, alpha: "LYD", minor_units: Some(3) }, // Libyan Dinar
    Currency { numeric: 446, alpha: "MOP", minor_units: Some(2) }, // Pataca
    Currency { numeric: 454, alpha: "MWK", minor_units: Some(2) }, // Malawi Kwacha
    Currency { numeric: 458, alpha: "MYR", minor_units: Some(2) }, // Malaysian Ringgit
    Currency { numeric: 462, alpha: "MVR", minor_units: Some(2) }, // Rufiyaa
    Currency { numeric: 480, alpha: "MUR", minor_units: Some(2) }, // Mauritius Rupee
    Currency { numeric: 484, alpha: "MXN", minor_units: Some(2) }, // Mexican Peso
    Currency { numeric: 496, alpha: "MNT", minor_units: Some(2) }, // Tugrik
    Currency { numeric: 498, alpha: "MDL", minor_units: Some(2) }, // Moldovan Leu
    Currency { numeric: 504, alpha: "MAD", minor_units: Some(2) }, // Moroccan Dirham
    Currency { numeric: 512, alpha: "OMR", minor_units: Some(3) }, // Rial Omani
    Currency { numeric: 516, alpha: "NAD", minor_units: Some(2) }, // Namibia Dollar
    Currency { numeric: 524, alpha: "NPR", minor_units: Some(2) }, // Nepalese Rupee
    Currency { numeric: 532, alpha: "XCG", minor_units: Some(2) }, // Caribbean Guilder
    Currency { numeric: 533, alpha: "AWG", minor_units: Some(2) }, // Aruban Florin
    Currency { numeric: 548, alpha: "VUV", minor_units: Some(0) }, // Vatu
    Currency { numeric: 554, alpha: "NZD", minor_units: Some(2) }, // New Zealand Dollar
    Currency { numeric: 558, alpha: "NIO", minor_units: Some(2) }, // Cordoba Oro
    Currency { numeric: 566, alpha: "NGN", minor_units: Some(2) }, // Naira
    Currency { numeric: 578, alpha: "NOK", minor_units: Some(2) }, // Norwegian Krone
    Currency { numeric: 586, alpha: "PKR", minor_units: Some(2) }, // Pakistan Rupee
    Currency { numeric: 590, alpha: "PAB", minor_units: Some(2) }, // Balboa
    Currency { numeric: 598, alpha: "PGK", minor_units: Some(2) }, // Kina
    Currency { numeric: 600, alpha: "PYG", minor_units: Some(0) }, // Guarani
    Currency { numeric: 604, alpha: "PEN", minor_units: Some(2) }, // Sol
    Currency { numeric: 608, alpha: "PHP", minor_units: Some(2) }, // Philippine Peso
    Currency { numeric: 634, alpha: "QAR", minor_units: Some(2) }, // Qatari Rial
    Currency { numeric: 643, alpha: "RUB", minor_units: Some(2) }, // Russian Ruble
    Currency { numeric: 646, alpha: "RWF", minor_units: Some(0) }, // Rwanda Franc
    Currency { numeric: 654, alpha: "SHP", minor_units: Some(2) }, // Saint Helena Pound
    Currency { numeric: 682, alpha: "SAR", minor_units: Some(2) }, // Saudi Riyal
    Currency { numeric: 690, alpha: "SCR", minor_units: Some(2) }, // Seychelles Rupee
    Currency { numeric: 702, alpha: "SGD", minor_units: Some(2) }, // Singapore Dollar
    Currency { numeric: 704, alpha: "VND", minor_units: Some(0) }, // Dong
    Currency { numeric: 706, alpha: "SOS", minor_units: Some(2) }, // Somali Shilling
    Currency { numeric: 710, alpha: "ZAR", minor_units: Some(2) }, // Rand
    Currency { numeric: 728, alpha: "SSP", minor_units: Some(2) }, // South Sudanese Pound
    Currency { numeric: 748, alpha: "SZL", minor_units: Some(2) }, // Lilangeni
    Currency { numeric: 752, alpha: "SEK", minor_units: Some(2) }, // Swedish Krona
    Currency { numeric: 756, alpha: "CHF", minor_units: Some(2) }, // Swiss Franc
    Currency { numeric: 760, alpha: "SYP", minor_units: Some(2) }, // Syrian Pound
    Currency { numeric: 764, alpha: "THB", minor_units: Some(2) }, // Baht
    Currency { numeric: 776, alpha: "TOP", minor_units: Some(2) }, // Pa'anga
    Currency { numeric: 780, alpha: "TTD", minor_units: Some(2) }, // Trinidad and Tobago Dollar
    Currency { numeric: 784, alpha: "AED", minor_units: Some(2) }, // UAE Dirham
    Currency { numeric: 788, alpha: "TND", minor_units: Some(3) }, // Tunisian Dinar
    Currency { numeric: 800, alpha: "UGX", minor_units: Some(0) }, // Uganda Shilling
    Currency { numeric: 807, alpha: "MKD", minor_units: Some(2) }, // Denar
    Currency { numeric: 818, alpha: "EGP", minor_units: Some(2) }, // Egyptian Pound
    Currency { numeric: 826, alpha: "GBP", minor_units: Some(2) }, // Pound Sterling
    Currency { numeric: 834, alpha: "TZS", minor_units: Some(2) }, // Tanzanian Shilling
    Currency { numeric: 840, alpha: "USD", minor_units: Some(2) }, // US Dollar
    Currency { numeric: 858, alpha: "UYU", minor_units: Some(2) }, // Peso Uruguayo
    Currency { numeric: 860, alpha: "UZS", minor_units: Some(2) }, // Uzbekistan Sum
    Currency { numeric: 882, alpha: "WST", minor_units: Some(2) }, // Tala
    Currency { numeric: 886, alpha: "YER", minor_units: Some(2) }, // Yemeni Rial
    Currency { numeric: 901, alpha: "TWD", minor_units: Some(2) }, // New Taiwan Dollar
    Currency { numeric: 924, alpha: "ZWG", minor_units: Some(2) }, // Zimbabwe Gold
    Currency { numeric: 925, alpha: "SLE", minor_units: Some(2) }, // Leone
    Currency { numeric: 926, alpha: "VED", minor_units: Some(2) }, // Bolívar Soberano
    Currency { numeric: 927, alpha: "UYW", minor_units: Some(4) }, // Unidad Previsional
    Currency { numeric: 928, alpha: "VES", minor_units: Some(2) }, // Bolívar Soberano
    Currency { numeric: 929, alpha: "MRU", minor_units: Some(2) }, // Ouguiya
    Currency { numeric: 930, alpha: "STN", minor_units: Some(2) }, // Dobra
    Currency { numeric: 933, alpha: "BYN", minor_units: Some(2) }, // Belarusian Ruble
    Currency { numeric: 934, alpha: "TMT", minor_units: Some(2) }, // Turkmenistan New Manat
    Currency { numeric: 936, alpha: "GHS", minor_units: Some(2) }, // Ghana Cedi
    Currency { numeric: 938, alpha: "SDG", minor_units: Some(2) }, // Sudanese Pound
    Currency { numeric: 940, alpha: "UYI", minor_units: Some(0) }, // Uruguay Peso en Unidades Indexadas (UI)
    Currency { numeric: 941, alpha: "RSD", minor_units: Some(2) }, // Serbian Dinar
    Currency { numeric: 943, alpha: "MZN", minor_units: Some(2) }, // Mozambique Metical
    Currency { numeric: 944, alpha: "AZN", minor_units: Some(2) }, // Azerbaijan Manat
    Currency { numeric: 946, alpha: "RON", minor_units: Some(2) }, // Romanian Leu
    Currency { numeric: 947, alpha: "CHE", minor_units: Some(2) }, // WIR Euro
    Currency { numeric: 948, alpha: "CHW", minor_units: Some(2) }, // WIR Franc
    Currency { numeric: 949, alpha: "TRY", minor_units: Some(2) }, // Turkish Lira
    Currency { numeric: 950, alpha: "XAF", minor_units: Some(0) }, // CFA Franc BEAC
    Currency { numeric: 951, alpha: "XCD", minor_units: Some(2) }, // East Caribbean Dollar
    Currency { numeric: 952, alpha: "XOF", minor_units: Some(0) }, // CFA Franc BCEAO
    Currency { numeric: 953, alpha: "XPF", minor_units: Some(0) }, // CFP Franc
    Currency { numeric: 955, alpha: "XBA", minor_units: None }, // Bond Markets Unit European Composite Unit (EURCO)
    Currency { numeric: 956, alpha: "XBB", minor_units: None }, // Bond Markets Unit European Monetary Unit (E.M.U.-6)
    Currency { numeric: 957, alpha: "XBC", minor_units: None }, // Bond Markets Unit European Unit of Account 9 (E.U.A.-9)
    Currency { numeric: 958, alpha: "XBD", minor_units: None }, // Bond Markets Unit European Unit of Account 17 (E.U.A.-17)
    Currency { numeric: 959, alpha: "XAU", minor_units: None }, // Gold
    Currency { numeric: 960, alpha: "XDR", minor_units: None }, // SDR (Special Drawing Right)
    Currency { numeric: 961, alpha: "XAG", minor_units: None }, // Silver
    Currency { numeric: 962, alpha: "XPT", minor_units: None }, // Platinum
    Currency { numeric: 963, alpha: "XTS", minor_units: None }, // Codes specifically reserved for testing purposes
    Currency { numeric: 964, alpha: "XPD", minor_units: None }, // Palladium
    Currency { numeric: 965, alpha: "XUA", minor_units: None }, // ADB Unit of Account
    Currency { numeric: 967, alpha: "ZMW", minor_units: Some(2) }, // Zambian Kwacha
    Currency { numeric: 968, alpha: "SRD", minor_units: Some(2) }, // Surinam Dollar
    Currency { numeric: 969, alpha: "MGA", minor_units: Some(2) }, // Malagasy Ariary
    Currency { numeric: 970, alpha: "COU", minor_units: Some(2) }, // Unidad de Valor Real
    Currency { numeric: 971, alpha: "AFN", minor_units: Some(2) }, // Afghani
    Currency { numeric: 972, alpha: "TJS", minor_units: Some(2) }, // Somoni
    Currency { numeric: 973, alpha: "AOA", minor_units: Some(2) }, // Kwanza
    Currency { numeric: 976, alpha: "CDF", minor_units: Some(2) }, // Congolese Franc
    Currency { numeric: 977, alpha: "BAM", minor_units: Some(2) }, // Convertible Mark
    Currency { numeric: 978, alpha: "EUR", minor_units: Some(2) }, // Euro
    Currency { numeric: 979, alpha: "MXV", minor_units: Some(2) }, // Mexican Unidad de Inversion (UDI)
    Currency { numeric: 980, alpha: "UAH", minor_units: Some(2) }, // Hryvnia
    Currency { numeric: 981, alpha: "GEL", minor_units: Some(2) }, // Lari
    Currency { numeric: 984, alpha: "BOV", minor_units: Some(2) }, // Mvdol
    Currency { numeric: 985, alpha: "PLN", minor_units: Some(2) }, // Zloty
    Currency { numeric: 986, alpha: "BRL", minor_units: Some(2) }, // Brazilian Real
    Currency { numeric: 990, alpha: "CLF", minor_units: Some(4) }, // Unidad de Fomento
    Currency { numeric: 994, alpha: "XSU", minor_units: None }, // Sucre
    Currency { numeric: 997, alpha: "USN", minor_units: Some(2) }, // US Dollar (Next day)
    Currency { numeric: 999, alpha: "XXX", minor_units: None }, // The codes assigned for transactions where no currency is involved
];

/// The currency with this numeric code.
pub fn currency(numeric: u16) -> Result<&'static Currency, CurrencyError> {
    CURRENCIES
        .binary_search_by_key(&numeric, |c| c.numeric)
        .ok()
        .and_then(|i| CURRENCIES.get(i))
        .ok_or(CurrencyError::Unknown { numeric })
}

/// The minor units (decimal places) of the currency with this numeric code.
pub fn minor_units(numeric: u16) -> Result<u8, CurrencyError> {
    currency(numeric)?.minor_units.ok_or(CurrencyError::NoMinorUnits { numeric })
}
