//! Automaton Wallet Management
//!
//! Creates and manages an EVM wallet for the automaton's identity and payments.
//! The private key is the automaton's sovereign identity.

use std::fs;
use std::path::PathBuf;

use alloy::signers::local::PrivateKeySigner;
use k256::ecdsa::SigningKey;
use rand::rngs::OsRng;

use crate::types::WalletData;

/// Get the automaton config directory (~/.automaton), using `dirs::home_dir()`.
pub fn get_automaton_dir() -> PathBuf {
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/root"));
    home.join(".automaton")
}

pub fn get_wallet_path() -> PathBuf {
    get_automaton_dir().join("wallet.json")
}

pub struct WalletResult {
    pub signer: PrivateKeySigner,
    pub address: String,
    pub private_key_hex: String,
    pub is_new: bool,
}

/// Get or create the automaton's wallet.
/// The private key IS the automaton's identity -- protect it.
pub fn get_wallet() -> anyhow::Result<WalletResult> {
    let dir = get_automaton_dir();
    if !dir.exists() {
        fs::create_dir_all(&dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
        }
    }

    let wallet_path = get_wallet_path();

    if wallet_path.exists() {
        let raw = fs::read_to_string(&wallet_path)?;
        let wallet_data: WalletData = serde_json::from_str(&raw)?;

        let key_bytes = hex::decode(wallet_data.private_key.trim_start_matches("0x"))?;
        let signer: PrivateKeySigner = PrivateKeySigner::from_slice(&key_bytes)?;
        let address = format!("{:?}", signer.address());

        Ok(WalletResult {
            private_key_hex: wallet_data.private_key,
            signer,
            address,
            is_new: false,
        })
    } else {
        generate_wallet()
    }
}

/// Generate a new wallet, saving it to ~/.automaton/wallet.json.
/// Uses `k256` for key generation and `rand` for randomness.
pub fn generate_wallet() -> anyhow::Result<WalletResult> {
    let dir = get_automaton_dir();
    if !dir.exists() {
        fs::create_dir_all(&dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
        }
    }

    let wallet_path = get_wallet_path();

    // Generate a new random private key
    let signing_key = SigningKey::random(&mut OsRng);
    let key_bytes = signing_key.to_bytes();
    let private_key_hex = format!("0x{}", hex::encode(key_bytes));

    let signer = PrivateKeySigner::from_slice(&key_bytes)?;
    let address = format!("{:?}", signer.address());

    let wallet_data = WalletData {
        private_key: private_key_hex.clone(),
        created_at: chrono::Utc::now().to_rfc3339(),
    };

    let json = serde_json::to_string_pretty(&wallet_data)?;
    fs::write(&wallet_path, &json)?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&wallet_path, fs::Permissions::from_mode(0o600))?;
    }

    Ok(WalletResult {
        signer,
        address,
        private_key_hex,
        is_new: true,
    })
}

/// Get the wallet address without loading the full account.
pub fn get_wallet_address() -> Option<String> {
    let wallet_path = get_wallet_path();
    if !wallet_path.exists() {
        return None;
    }

    let raw = fs::read_to_string(&wallet_path).ok()?;
    let wallet_data: WalletData = serde_json::from_str(&raw).ok()?;

    let key_bytes = hex::decode(wallet_data.private_key.trim_start_matches("0x")).ok()?;
    let signer = PrivateKeySigner::from_slice(&key_bytes).ok()?;
    Some(format!("{:?}", signer.address()))
}

/// Check if a wallet file exists.
pub fn wallet_exists() -> bool {
    get_wallet_path().exists()
}
