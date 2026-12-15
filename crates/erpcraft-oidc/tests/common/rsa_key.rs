// SPDX-License-Identifier: AGPL-3.0-only
//! The RSA key of the made-up provider, 2048 bits, in base64url parts as RFC 7518 names them.
//! Made once for these tests from a fixed seed, so it protects nothing and is used nowhere else.

pub const N: &str = concat!(
    "vIeQs3DW7-ShnO3pEERF-s6Z8cxHdHtoPIMDj98SB5bQwADpN1GfuUGPRGs1Uo5ScdU2KIuTTfb2taOX",
    "51c6nYWpy68HkaofJM34D9VzbcDrJzTS5tr7xghH5l69qhdHt2JAZFHrEFvWbJsHp9yzFUCYGC1TZ1xY",
    "SV6kqg02Z0sWjD55Je0BfRkcWSDJ0H6D_pqKEWlagJVuZix6cTruBrFJkoQWetK1TTZzIcNM9gjWDaJI",
    "an0Y0Or_VA3wESFgBJFQ9z6a88B8w0Dp6pYZI6rWyx6OV_eQdUaVoyovRFya3VR_Nq5V1VOP8GC7Ztg6",
    "A2ilRtvRTQ8IMFAtRRJK3Q",
);
pub const E: &str = "AQAB";
pub const D: &str = concat!(
    "HJpYutC422aNmniB7qTdFSM5OfUrNiHu-5dI-A_49UvNWgQJXgo1OG8Y5GF7ko3jNkAJ2nbqn16DqaUr",
    "S77xNqrryupANLphxTy2kPhqbdFiG-2ovbuljTL-bZYcIm0rxUfTyySejDnSu2F99NrIFMZbDPf7emgJ",
    "QQBp7R7aDSuVix_goSFKqPAEe-w0xEF-c3B8YxW472n0_4FJDE3nAQo-0Jr80wtG1tGHxR855PW2U8t5",
    "QHpMrXNHKbQugceRdcGrFaTGId3B0nEDmcvLvu680NPOHWhDhB2KYDtD27BociLfHgsG8JqCGsXVVhB7",
    "R05nFMS4b5iCNdcCderIZQ",
);
pub const P: &str = concat!(
    "4siLOv96KAUbYMRK0Qt3mHcDOInGU_Bu23b8ENX_fRfmeCjPqeMRfwrWRfXR0ZCfuYTKjUDqWPhizw04",
    "oI1k5yLEAAZs26gaaHfDf-U_7yY8yVzEy74waBvSYUVwpxLwy9F_ATu5fh6ipBnt6QfX913f3W9j1tgi",
    "xjZPzTwmBcM",
);
pub const Q: &str = concat!(
    "1NFi-IFJBDPScQvLN7VkXNEtTDyvaMiQiXkvNsRgdQCTrBV-Ap5Ks-AQp8LLK6C9wmhoK1EHYNIsdn0S",
    "okqaK915J3RjjpDvpVI9YYDpKf84P4uia0MhYFAoa1DIikEETaeekVgUJrA-LOsSwf-w85VzZp4VkajH",
    "PScn1lE9Qt8",
);
pub const DP: &str = concat!(
    "hyfh4o1zrfotMOSLej6NTi5PmxhxPIFkcCNfYmFHXLQrxJz99k-_k6lPvm4cV_sLVjNPzBNOFywhJyjI",
    "ANeDtUTA7wrlQZvT8UK_Hq_wBIUTYSaKmqqEiudZ4GLUGp5tJ-t497EygXmckJRrd6AXE_O8gWnrZJV3",
    "VA32TWh1eKU",
);
pub const DQ: &str = concat!(
    "jJrGW873Ecq3N68GFYlHhLdCyUKy1XTlYZ5qHjICVGsMJb6RYWN5kXvxJRVirDFoDeBzKmM_j61saOBb",
    "hlPpph-OIw4XlKKXYk-CdD_6TJ_tZrZ3mYxhqcNr4PMfe5BXKoMbFYXu0lzQx1aMLxYir9xGwT6im3i6",
    "IeITxNopsls",
);
pub const QINV: &str = concat!(
    "KqTqMuw-3A82UU2AX5p9FPlLkUUeJYGy70GAoHRt73QQng7hqmwvm0O-oLAnFGUm6qc8_ZLzJcpni-aW",
    "Masz_MK0tMz1bZpKVfB-Twf7pNh2PKWiVEal5KZ4J4gkYTG0QUeXQAe_aHf4FmP6xHAZkdAwODbGrUFk",
    "7wnS315OgeE",
);
