use std::fs;
use std::path::{Path, PathBuf};

use rcgen::{BasicConstraints, DistinguishedName, DnType, IsCa, Issuer, KeyPair, KeyUsagePurpose};

use crate::config::config_dir;

pub type CaIssuer = Issuer<'static, KeyPair>;

/// Load zed's CA from the config dir, or create it on first use.
/// Returns the issuer (for signing leaf certificates) and the path of the public certificate.
pub fn load_ca() -> Result<(CaIssuer, PathBuf), String> {
    let dir = config_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let cert_path = dir.join("ca.crt.pem");
    let key_path = dir.join("ca.key.pem");

    if let (Ok(cert_pem), Ok(key_pem)) = (
        fs::read_to_string(&cert_path),
        fs::read_to_string(&key_path),
    ) {
        tighten_perms(&key_path);
        let key = KeyPair::from_pem(&key_pem).map_err(|e| format!("bad saved CA key: {e}"))?;
        let issuer = Issuer::from_ca_cert_pem(&cert_pem, key)
            .map_err(|e| format!("bad saved CA cert: {e}"))?;
        return Ok((issuer, cert_path));
    }

    let key = KeyPair::generate().map_err(|e| format!("keygen: {e}"))?;
    let mut params = rcgen::CertificateParams::new(vec!["Zed Local CA".to_string()])
        .map_err(|e| format!("ca params: {e}"))?;
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, "Zed Local CA");
    params.distinguished_name = dn;
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
    let cert = params
        .self_signed(&key)
        .map_err(|e| format!("self sign: {e}"))?;
    fs::write(&cert_path, cert.pem()).map_err(|e| format!("write CA cert: {e}"))?;
    write_private(&key_path, &key.serialize_pem()).map_err(|e| format!("write CA key: {e}"))?;
    let issuer = Issuer::new(params, key);
    Ok((issuer, cert_path))
}

/// Create a secret file readable only by the current user (0600 on Unix).
fn write_private(path: &Path, data: &str) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        f.write_all(data.as_bytes())
    }
    #[cfg(not(unix))]
    {
        // Windows: the %APPDATA% folder is already private to the user.
        fs::write(path, data)
    }
}

fn tighten_perms(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
}
