# The certificate parsec-idd is signed with in development.
#
#   scripts\idd-test-cert.ps1           make it, once, and print its thumbprint
#                                       for scripts/package-idd.sh
#   scripts\idd-test-cert.ps1 -Trust    have this PC trust it, as administrator
#   scripts\idd-test-cert.ps1 -Remove   undo that, as administrator
#
# A user-mode driver needs no more than a certificate the PC trusts: no test
# mode, and Secure Boot stays on. The private key stays in this account's store
# and can't be exported. Trusting it lets anything signed with that key run as
# trusted here, so remove the trust when done.

param([switch]$Trust, [switch]$Remove)

$ErrorActionPreference = 'Stop'
$subject = 'CN=parsec-idd development signing'
$stores = 'Root', 'TrustedPublisher'
if ($Remove) {
    foreach ($store in $stores) {
        Get-ChildItem "Cert:\LocalMachine\$store" | Where-Object Subject -EQ $subject | Remove-Item
    }
    'This PC no longer trusts it.'
    return
}
$cert = Get-ChildItem Cert:\CurrentUser\My | Where-Object Subject -EQ $subject |
    Sort-Object NotAfter -Descending | Select-Object -First 1
if (-not $cert) {
    $cert = New-SelfSignedCertificate -Type CodeSigningCert -Subject $subject `
        -KeyAlgorithm RSA -KeyLength 3072 -HashAlgorithm SHA256 -KeyUsage DigitalSignature `
        -KeyExportPolicy NonExportable -CertStoreLocation Cert:\CurrentUser\My `
        -NotAfter (Get-Date).AddYears(3)
}
if ($Trust) {
    $file = Join-Path ([IO.Path]::GetTempPath()) "$($cert.Thumbprint).cer"
    Export-Certificate -Cert $cert -FilePath $file | Out-Null
    foreach ($store in $stores) {
        Import-Certificate -FilePath $file -CertStoreLocation "Cert:\LocalMachine\$store" | Out-Null
    }
    Remove-Item $file
}
$cert.Thumbprint
