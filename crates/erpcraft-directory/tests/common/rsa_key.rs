// SPDX-License-Identifier: AGPL-3.0-only
//! The fake directory's server key: RSA, 2048 bits, PKCS #8. It is the key of the made-up
//! OpenID Connect provider (`crates/erpcraft-oidc/tests/common/rsa_key.rs`) written as PEM; it
//! was made for tests from a fixed seed and protects nothing. RSA because
//! Windows' TLS takes an RSA server key most readily.

pub const PEM: &str = "\
-----BEGIN PRIVATE KEY-----\n\
MIIEvgIBADANBgkqhkiG9w0BAQEFAASCBKgwggSkAgEAAoIBAQC8h5CzcNbv5KGc\n\
7ekQREX6zpnxzEd0e2g8gwOP3xIHltDAAOk3UZ+5QY9EazVSjlJx1TYoi5NN9va1\n\
o5fnVzqdhanLrweRqh8kzfgP1XNtwOsnNNLm2vvGCEfmXr2qF0e3YkBkUesQW9Zs\n\
mwen3LMVQJgYLVNnXFhJXqSqDTZnSxaMPnkl7QF9GRxZIMnQfoP+mooRaVqAlW5m\n\
LHpxOu4GsUmShBZ60rVNNnMhw0z2CNYNokhqfRjQ6v9UDfARIWAEkVD3PprzwHzD\n\
QOnqlhkjqtbLHo5X95B1RpWjKi9EXJrdVH82rlXVU4/wYLtm2DoDaKVG29FNDwgw\n\
UC1FEkrdAgMBAAECggEAHJpYutC422aNmniB7qTdFSM5OfUrNiHu+5dI+A/49UvN\n\
WgQJXgo1OG8Y5GF7ko3jNkAJ2nbqn16DqaUrS77xNqrryupANLphxTy2kPhqbdFi\n\
G+2ovbuljTL+bZYcIm0rxUfTyySejDnSu2F99NrIFMZbDPf7emgJQQBp7R7aDSuV\n\
ix/goSFKqPAEe+w0xEF+c3B8YxW472n0/4FJDE3nAQo+0Jr80wtG1tGHxR855PW2\n\
U8t5QHpMrXNHKbQugceRdcGrFaTGId3B0nEDmcvLvu680NPOHWhDhB2KYDtD27Bo\n\
ciLfHgsG8JqCGsXVVhB7R05nFMS4b5iCNdcCderIZQKBgQDiyIs6/3ooBRtgxErR\n\
C3eYdwM4icZT8G7bdvwQ1f99F+Z4KM+p4xF/CtZF9dHRkJ+5hMqNQOpY+GLPDTig\n\
jWTnIsQABmzbqBpod8N/5T/vJjzJXMTLvjBoG9JhRXCnEvDL0X8BO7l+HqKkGe3p\n\
B9f3Xd/db2PW2CLGNk/NPCYFwwKBgQDU0WL4gUkEM9JxC8s3tWRc0S1MPK9oyJCJ\n\
eS82xGB1AJOsFX4Cnkqz4BCnwssroL3CaGgrUQdg0ix2fRKiSpor3XkndGOOkO+l\n\
Uj1hgOkp/zg/i6JrQyFgUChrUMiKQQRNp56RWBQmsD4s6xLB/7DzlXNmnhWRqMc9\n\
JyfWUT1C3wKBgQCHJ+HijXOt+i0w5It6Po1OLk+bGHE8gWRwI19iYUdctCvEnP32\n\
T7+TqU++bhxX+wtWM0/ME04XLCEnKMgA14O1RMDvCuVBm9PxQr8er/AEhRNhJoqa\n\
qoSK51ngYtQanm0n63j3sTKBeZyQlGt3oBcT87yBaetklXdUDfZNaHV4pQKBgQCM\n\
msZbzvcRyrc3rwYViUeEt0LJQrLVdOVhnmoeMgJUawwlvpFhY3mRe/ElFWKsMWgN\n\
4HMqYz+PrWxo4FuGU+mmH44jDheUopdiT4J0P/pMn+1mtneZjGGpw2vg8x97kFcq\n\
gxsVhe7SXNDHVowvFiKv3EbBPqKbeLoh4hPE2imyWwKBgCqk6jLsPtwPNlFNgF+a\n\
fRT5S5FFHiWBsu9BgKB0be90EJ4O4apsL5tDvqCwJxRlJuqnPP2S8yXKZ4vmljGr\n\
M/zCtLTM9W2aSlXwfk8H+6TYdjylolRGpeSmeCeIJGExtEFHl0AHv2h3+BZj+sRw\n\
GZHQMDg2xq1BZO8J0t9eToHh\n\
-----END PRIVATE KEY-----\n\
";
