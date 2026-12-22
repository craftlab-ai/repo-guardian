use anyhow::Result;
use keyring::Entry;

const SERVICE_NAME: &str = "repo-guardian-rs";

/// Wrapper seguro sobre o cofre nativo do SO (Windows Credential Manager / macOS Keychain / Secret Service).
/// Usado apenas para tokens Git (GitHub/GitLab). Assinaturas de IA ficam sob gestão dos próprios CLIs BYOS.
pub struct SecretVault;

impl SecretVault {
    pub fn set_git_token(account: &str, token: &str) -> Result<()> {
        let entry = Entry::new(SERVICE_NAME, account)?;
        entry.set_password(token)?;
        Ok(())
    }

    pub fn get_git_token(account: &str) -> Result<Option<String>> {
        let entry = Entry::new(SERVICE_NAME, account)?;
        match entry.get_password() {
            Ok(secret) => Ok(Some(secret)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    pub fn delete_git_token(account: &str) -> Result<()> {
        let entry = Entry::new(SERVICE_NAME, account)?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(e.into()),
        }
    }
}
