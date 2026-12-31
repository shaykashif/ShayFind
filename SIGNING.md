# Signing ShayFind releases

Use the [repository environments](https://github.com/shaykashif/ShayFind/settings/environments) for setup. Each signing job requires approval from the repository owner on main. Keep all credentials out of issues, commits, chat and build logs. Signed binaries can disclose the publisher's legal name. Review the certificate identity before distribution.

## Apple Silicon Mac

1. On a trusted Mac, sign in to Xcode with the paid Developer Program account. In Xcode → Settings → Accounts (or Apple Accounts), select the team → Manage Certificates → + → **Developer ID Application**. Use the Account Holder account. [Apple certificate instructions](https://developer.apple.com/help/account/certificates/create-developer-id-certificates/).
2. In Keychain Access → login → My Certificates, expand the new certificate. Confirm its private key is present. Export the identity and private key together as a password-protected .p12 file. Choose a unique strong export password. Keep an encrypted backup. A .cer file alone cannot sign.
3. Find the ten-character Team ID in [Developer membership](https://developer.apple.com/account/). Generate a dedicated [app-specific password](https://support.apple.com/en-us/102654) for notarization. Keep your normal account password out of GitHub.
4. In **macos-signing**, add the environment variable `APPLE_TEAM_ID`. Add environment **secrets** `APPLE_ID` (account email), `APPLE_APP_PASSWORD` (app-specific password) and `MAC_P12_PASSWORD` (export password).
5. On that Mac, use the [GitHub CLI](https://cli.github.com/) to upload the fourth secret directly. Adjust the file path first. Base64 is reversible, so never paste the output into a message.

```bash
gh auth login
p12="$HOME/Downloads/ShayFind.p12"
if test -s "$p12"; then
  base64 < "$p12" | tr -d '\n' | gh secret set MAC_P12_BASE64 --env macos-signing --repo shaykashif/ShayFind
fi
```

Confirm all four secret names appear. Remove the temporary export after securing your backup. Approving a Mac run authorizes the runner to import this identity into a temporary keychain and submit the app to Apple for notarization.

## Windows x64

1. Review [Microsoft pricing](https://azure.microsoft.com/en-us/pricing/details/artifact-signing/) before creating paid resources. Follow the [Azure quickstart](https://learn.microsoft.com/en-us/azure/artifact-signing/quickstart). Use an **Individual** billing account matching your government ID. Register Microsoft.CodeSigning in the subscription, then create an Artifact Signing account. Record its name and regional endpoint from Overview.
2. In the signing account's Access control (IAM), give your user **Artifact Signing Identity Verifier** and ensure you have Reader access. In Identity validation, request **Public Trust → Individual**. Complete verification directly with Microsoft. After approval, create a **Public Trust** certificate profile linked to that validation. Record the profile name.
3. In Microsoft Entra ID → App registrations → New registration, create a dedicated single-tenant app named ShayFind GitHub Signing. Leave redirect URI blank. Copy the application (client) ID and directory (tenant) ID. In Certificates & secrets → Federated credentials → Add credential, choose **Other issuer** to enter the exact subject manually. Use these settings for this repository.

| Field | Value |
| --- | --- |
| Name | `shayfind-windows` |
| Issuer | `https://token.actions.githubusercontent.com` |
| Subject | `repo:shaykashif@47099202/ShayFind@1518744361:environment:windows-signing` |
| Audience | `api://AzureADTokenExchange` |

The subject uses this repository's [immutable GitHub IDs](https://docs.github.com/en/actions/reference/security/oidc#immutable-subject-claims). No client secret is needed. Recheck the subject after a transfer or rename.

4. Grant only [certificate profile signing permission](https://learn.microsoft.com/en-us/azure/artifact-signing/tutorial-assign-roles) to that app. In Azure Cloud Shell **Bash**, replace the placeholders and check the subscription and profile before running.

```bash
sub='<subscription ID>'
group='<resource group>'
account='<Artifact Signing account name>'
profile='<certificate profile name>'
client='<application client ID>'
scope="/subscriptions/$sub/resourceGroups/$group/providers/Microsoft.CodeSigning/codeSigningAccounts/$account/certificateProfiles/$profile"
az account set --subscription "$sub" &&
sp=$(az ad sp show --id "$client" --query id -o tsv) &&
az role assignment create --assignee-object-id "$sp" --assignee-principal-type ServicePrincipal \
  --role "Artifact Signing Certificate Profile Signer" --scope "$scope"
```

5. In **windows-signing**, add these six environment **variables**.

| Variable | Value |
| --- | --- |
| AZURE_CLIENT_ID | Application (client) ID |
| AZURE_TENANT_ID | Directory (tenant) ID |
| AZURE_SUBSCRIPTION_ID | Subscription ID |
| SIGNING_ACCOUNT | Artifact Signing account name |
| SIGNING_PROFILE | Public Trust profile name |
| SIGNING_ENDPOINT | Regional HTTPS endpoint from the account overview |

## Run and review

Open [Sign desktop release](https://github.com/shaykashif/ShayFind/actions/workflows/sign.yml). Run workflow on main for one configured platform at a time. Review the commit, workflows, scripts and tested binaries before approving the pending deployment. A Windows run signs the checked-in core executable and incurs usage against your Azure plan. A Mac run builds the bundle from the pinned inputs, signs nested code and the app, then notarizes and staples it.

Download the successful **ShayFind-signed-macOS** or **ShayFind-signed-Windows** artifact. Extract the outer GitHub archive to get the distribution ZIP and its SHA-256 sidecar. The macOS test artifact has only a local signature. Use the signed artifact for distribution. Verify the extracted download on another machine before release. This workflow leaves publication to the owner. Disable the environment credentials and revoke affected signing access immediately if compromised.
