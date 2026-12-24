use iced::{
    Alignment, Element, Length,
    widget::{Space, button, column, container, pick_list, row, text, text_input},
};

use crate::{
    domain::request::AuthType,
    message::{Message, RequestMsg},
    state::tabs::RequestTabState,
    ui::{
        icons::{self, eye, eye_closed},
        request::variables::{self, VariableSettings},
        styles::{self, tip},
        theme::{ICON_SM, MONO, Palette, TEXT_CAPTION, TEXT_LG, TEXT_MD, TEXT_SM, Tokens, UI_FONT},
    },
};

/// Width of the label column, so every field lines up.
const LABEL_WIDTH: f32 = 150.0;

/// A pick-list entry: the stored id (`AuthType::as_str`, what
/// `AuthTypeChanged` parses) plus the label people read. The list used to
/// show the raw ids — "apikey", "jwt-user" — straight from the enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Choice {
    id: &'static str,
    label: &'static str,
}

impl std::fmt::Display for Choice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(crate::i18n::tr(self.label))
    }
}

const AUTH_TYPES: &[Choice] = &[
    Choice {
        id: "none",
        label: "No Auth",
    },
    Choice {
        id: "bearer",
        label: "Bearer Token",
    },
    Choice {
        id: "basic",
        label: "Basic Auth",
    },
    Choice {
        id: "apikey",
        label: "API Key",
    },
    Choice {
        id: "jwt-user",
        label: "JWT (HS256)",
    },
    Choice {
        id: "cookie",
        label: "Cookie",
    },
    Choice {
        id: "oauth2",
        label: "OAuth 2.0",
    },
    Choice {
        id: "digest",
        label: "Digest Auth",
    },
    Choice {
        id: "ntlm",
        label: "NTLM Auth",
    },
    Choice {
        id: "awsv4",
        label: "AWS SigV4",
    },
    Choice {
        id: "oauth1",
        label: "OAuth 1.0",
    },
];

const OAUTH2_GRANTS: &[Choice] = &[
    Choice {
        id: "",
        label: "Authorization Code",
    },
    Choice {
        id: "device_code",
        label: "Device Code",
    },
    Choice {
        id: "client_credentials",
        label: "Client Credentials",
    },
    Choice {
        id: "password",
        label: "Password Credentials",
    },
];

const CREDENTIALS_PLACEMENTS: &[Choice] = &[
    Choice {
        id: "basic_auth_header",
        label: "Basic Auth Header",
    },
    Choice {
        id: "body",
        label: "Request Body",
    },
];

const OAUTH1_METHODS: &[Choice] = &[
    Choice {
        id: "HMAC-SHA1",
        label: "HMAC-SHA1",
    },
    Choice {
        id: "HMAC-SHA256",
        label: "HMAC-SHA256",
    },
    Choice {
        id: "HMAC-SHA512",
        label: "HMAC-SHA512",
    },
    Choice {
        id: "PLAINTEXT",
        label: "PLAINTEXT",
    },
    Choice {
        id: "RSA-SHA1",
        label: "RSA-SHA1",
    },
    Choice {
        id: "RSA-SHA256",
        label: "RSA-SHA256",
    },
    Choice {
        id: "RSA-SHA512",
        label: "RSA-SHA512",
    },
];

const OAUTH1_PRIVATE_KEY_TYPES: &[Choice] = &[
    Choice {
        id: "text",
        label: "Text",
    },
    Choice {
        id: "file",
        label: "File",
    },
];

const OAUTH1_PLACEMENTS: &[Choice] = &[
    Choice {
        id: "header",
        label: "Header",
    },
    Choice {
        id: "query",
        label: "Query Params",
    },
    Choice {
        id: "body",
        label: "Body",
    },
];

const KEY_LOCATIONS: &[Choice] = &[
    Choice {
        id: "header",
        label: "Header",
    },
    Choice {
        id: "query",
        label: "Query Params",
    },
];

fn choice(list: &'static [Choice], id: &str) -> Option<Choice> {
    list.iter().copied().find(|c| c.id == id)
}

pub fn view<'a>(
    tab: &'a RequestTabState,
    settings: &VariableSettings,
    request_key: &str,
    active_auth_extensions: &[(String, String)],
    selected_auth_extension: Option<&str>,
    t: &'a Tokens,
) -> Element<'a, Message> {
    let type_picker = row![
        field_label("Type"),
        container(
            pick_list(
                AUTH_TYPES,
                choice(AUTH_TYPES, tab.auth_type.as_str()),
                |c: Choice| Message::Request(RequestMsg::AuthTypeChanged(c.id.to_owned()))
            )
            .text_size(TEXT_SM)
            .padding([5, 10])
            .style(styles::pick_list)
            .width(Length::Fill),
        )
        .width(Length::Fill),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    let fields: Element<Message> = match &tab.auth_type {
        AuthType::Bearer => column![
            labeled_input(settings, "Token", "Paste a token", &tab.bearer_token, |s| {
                Message::Request(RequestMsg::BearerTokenChanged(s))
            }),
            hint("Sent as  Authorization: Bearer <token>"),
        ]
        .spacing(6)
        .into(),

        AuthType::Basic => {
            let (eye_icon, eye_tip) = if tab.show_basic_pass {
                (eye_closed(), crate::i18n::tr("Hide password"))
            } else {
                (eye(), crate::i18n::tr("Show password"))
            };

            column![
                labeled_input(settings, "Username", "Username", &tab.basic_user, |s| {
                    Message::Request(RequestMsg::BasicUserChanged(s))
                }),
                row![
                    labeled_input_secure(
                        settings,
                        "Password",
                        "Password",
                        &tab.basic_pass,
                        !tab.show_basic_pass,
                        |s| { Message::Request(RequestMsg::BasicPassChanged(s)) }
                    ),
                    tip(
                        button(eye_icon.size(ICON_SM).color(Palette::text_muted()))
                            .on_press_maybe(
                                (!tab.basic_pass.is_empty()).then_some(Message::Request(
                                    RequestMsg::ToggleBasicPassVisibility
                                ))
                            )
                            .style(styles::ghost_button)
                            .padding(6),
                        eye_tip,
                    ),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
                hint("Sent as  Authorization: Basic base64(username:password)"),
            ]
            .spacing(6)
            .into()
        }

        AuthType::ApiKey => column![
            labeled_input(settings, "Key", "e.g. X-API-Key", &tab.api_key_name, |s| {
                Message::Request(RequestMsg::ApiKeyNameChanged(s))
            }),
            labeled_input(
                settings,
                "Value",
                "Paste the key",
                &tab.api_key_value,
                |s| { Message::Request(RequestMsg::ApiKeyValueChanged(s)) }
            ),
            row![
                field_label("Add to"),
                container(
                    pick_list(
                        KEY_LOCATIONS,
                        choice(KEY_LOCATIONS, tab.api_key_location.as_str()),
                        |c: Choice| Message::Request(RequestMsg::ApiKeyLocationChanged(
                            c.id.to_owned()
                        ))
                    )
                    .text_size(TEXT_SM)
                    .padding([5, 10])
                    .style(styles::pick_list)
                    .width(Length::Fill),
                )
                .width(Length::Fill),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        ]
        .spacing(6)
        .into(),

        AuthType::Cookie => column![
            labeled_input(
                settings,
                "Cookie",
                "name=value; other=value",
                &tab.cookie_string,
                |s| { Message::Request(RequestMsg::CookieStringChanged(s)) }
            ),
            hint("Sent as the Cookie header on every request from this tab"),
        ]
        .spacing(6)
        .into(),

        AuthType::JwtUser => column![
            labeled_input(
                settings,
                "Subject",
                "sub claim, e.g. user-42",
                &tab.jwt_subject,
                |s| { Message::Request(RequestMsg::JwtSubjectChanged(s)) }
            ),
            labeled_input(
                settings,
                "Secret",
                "HMAC signing secret",
                &tab.jwt_secret,
                |s| { Message::Request(RequestMsg::JwtSecretChanged(s)) }
            ),
            row![
                field_label("Algorithm"),
                container(
                    pick_list(&["HS256"][..], Some(tab.jwt_algo.as_str()), |s| {
                        Message::Request(RequestMsg::JwtAlgoChanged(s.to_owned()))
                    })
                    .text_size(TEXT_SM)
                    .padding([5, 10])
                    .style(styles::pick_list)
                    .width(Length::Fill),
                )
                .width(Length::Fill),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            hint("A fresh token is signed for every request (exp = now + 1h)"),
        ]
        .spacing(6)
        .into(),

        AuthType::OAuth2 => {
            use crate::message::AuthField as F;
            let grant = tab.oauth_grant.as_str();
            let is_browser = grant.is_empty() || grant == "authorization_code";
            let is_device = grant == "device_code";
            let is_interactive = is_browser || is_device;
            let has_token_url = !tab.oauth_token_url.trim().is_empty();
            let has_client_id = !tab.oauth_client_id.trim().is_empty();
            let can_get_token = is_interactive
                && has_token_url
                && has_client_id
                && if is_device {
                    !tab.oauth_device_url.trim().is_empty()
                } else {
                    !tab.oauth_auth_url.trim().is_empty()
                }
                && !tab.oauth_in_flight;
            let can_refresh = has_token_url
                && has_client_id
                && !tab.oauth_refresh_token.is_empty()
                && !tab.oauth_in_flight;
            // The revoke handler derives the endpoint from the Access
            // Token URL when the Revocation URL field is empty (and
            // says so when it cannot), so a held token is enough here.
            let can_revoke = (!tab.oauth_refresh_token.is_empty()
                || !tab.oauth_access_token.is_empty())
                && !tab.oauth_in_flight;
            let can_load_saved = has_token_url && has_client_id && !tab.oauth_in_flight;
            let mut fields = column![picker_row(
                "Grant Type",
                OAUTH2_GRANTS,
                if is_browser { "" } else { grant },
                F::OauthGrant,
            )]
            .spacing(6);
            if is_browser {
                fields = fields.push(labeled_input(
                    settings,
                    "Auth URL",
                    "https://provider.example/authorize",
                    &tab.oauth_auth_url,
                    |s| Message::Request(RequestMsg::OAuthAuthUrlChanged(s)),
                ));
            }
            if is_device {
                fields = fields.push(auth_field_input(
                    settings,
                    "Device Auth URL",
                    "https://provider.example/device_authorization",
                    tab,
                    F::OauthDeviceUrl,
                    false,
                ));
            }
            fields = fields.push(labeled_input(
                settings,
                "Access Token URL",
                "https://provider.example/token",
                &tab.oauth_token_url,
                |s| Message::Request(RequestMsg::OAuthTokenUrlChanged(s)),
            ));
            fields = fields.push(labeled_input(
                settings,
                "Client ID",
                "Client ID",
                &tab.oauth_client_id,
                |s| Message::Request(RequestMsg::OAuthClientIdChanged(s)),
            ));
            if grant == "password" {
                fields = fields
                    .push(auth_field_input(
                        settings,
                        "Username",
                        "Username",
                        tab,
                        F::OauthUsername,
                        false,
                    ))
                    .push(auth_field_input(
                        settings,
                        "Password",
                        "Password",
                        tab,
                        F::OauthPassword,
                        true,
                    ));
            }
            fields = fields.push(labeled_input(
                settings,
                "Scope",
                "read write",
                &tab.oauth_scopes,
                |s| Message::Request(RequestMsg::OAuthScopesChanged(s)),
            ));
            fields = fields.push(token_status(tab));
            if let Some(prompt) = &tab.oauth_device_prompt {
                fields = fields.push(device_prompt(prompt));
            }
            // Main actions stay visible; refresh/load/revoke and the
            // long explanations live under Advanced below.
            let revoke_action = (
                "Revoke tokens",
                can_revoke.then_some(Message::Request(RequestMsg::OAuthRevoke)),
            );
            let mut advanced_actions = Vec::new();
            if is_interactive {
                let mut actions = vec![(
                    if is_device {
                        "Get device code"
                    } else {
                        "Get token in browser"
                    },
                    can_get_token.then_some(Message::Request(RequestMsg::OAuthGetToken)),
                )];
                if tab.oauth_in_flight {
                    actions.push((
                        "Cancel",
                        Some(Message::Request(RequestMsg::OAuthCancelFlow)),
                    ));
                }
                fields = fields.push(action_rows(actions));
                advanced_actions.push((
                    "Refresh token",
                    can_refresh.then_some(Message::Request(RequestMsg::OAuthRefreshToken)),
                ));
                advanced_actions.push((
                    "Load saved token",
                    can_load_saved.then_some(Message::Request(RequestMsg::OAuthLoadSavedToken)),
                ));
            }
            advanced_actions.push(revoke_action);

            let advanced_open = tab.oauth_advanced_open;
            fields = fields.push(
                button(
                    row![
                        if advanced_open {
                            icons::chevron_down().size(12)
                        } else {
                            icons::chevron_right().size(12)
                        },
                        text("Advanced").size(TEXT_SM),
                    ]
                    .spacing(4)
                    .align_y(Alignment::Center),
                )
                .on_press(Message::Request(RequestMsg::OAuthAdvancedToggled))
                .padding([4, 2])
                .style(styles::ghost_button),
            );
            if advanced_open {
                // The one Revocation URL field, for every grant: bound
                // to the persisted `oauth_revoke_url` the revoke handler
                // reads (empty derives `/token` -> `/revoke`).
                fields = fields
                    .push(auth_field_input(
                        settings,
                        "Revocation URL",
                        "https://provider.example/revoke (optional)",
                        tab,
                        F::OauthRevokeUrl,
                        false,
                    ))
                    .push(labeled_input_secure(
                        settings,
                        "Client Secret",
                        "Client secret (empty for a public PKCE/device client)",
                        &tab.oauth_client_secret,
                        true,
                        |s| Message::Request(RequestMsg::OAuthClientSecretChanged(s)),
                    ));
                if !is_interactive {
                    fields = fields.push(picker_row(
                        "Credentials Placement",
                        CREDENTIALS_PLACEMENTS,
                        if tab.oauth_credentials_placement.is_empty() {
                            "basic_auth_header"
                        } else {
                            &tab.oauth_credentials_placement
                        },
                        F::OauthCredentialsPlacement,
                    ));
                }
                fields = fields
                    .push(labeled_input_secure(
                        settings,
                        "Access Token",
                        "Paste the access token",
                        &tab.oauth_access_token,
                        true,
                        |s| Message::Request(RequestMsg::OAuthAccessTokenChanged(s)),
                    ))
                    .push(action_rows(advanced_actions))
                    .push(hint(if is_device {
                        "Approve the code on another device; the token is saved to this request and the local token store"
                    } else if is_interactive {
                        "Authorization code + PKCE (S256) in your browser; the token is saved to this request and the local token store"
                    } else {
                        "A token is fetched from the Access Token URL when sent, unless a saved Access Token is still valid"
                    }))
                    .push(hint(
                        "Revocation URL may stay empty: it is derived from the Access Token URL (/token \u{2192} /revoke). \
                         Sent as  Authorization: Bearer <access token> when one is set. \
                         A refresh token is traded automatically when the access token expires; \
                         if the provider rejects it, it is cleared and you sign in again.",
                    ));
            }
            fields.into()
        }

        AuthType::Digest => {
            use crate::message::AuthField as F;
            column![
                auth_field_input(settings, "Username", "Username", tab, F::DigestUser, false),
                auth_field_input(settings, "Password", "Password", tab, F::DigestPass, true),
                hint("Answers the server's Digest challenge (RFC 7616) when sent"),
            ]
            .spacing(6)
            .into()
        }

        AuthType::Ntlm => {
            use crate::message::AuthField as F;
            column![
                auth_field_input(settings, "Username", "Username", tab, F::NtlmUser, false),
                auth_field_input(settings, "Password", "Password", tab, F::NtlmPass, true),
                auth_field_input(settings, "Domain", "Domain", tab, F::NtlmDomain, false),
                hint("Runs the NTLM handshake when sent"),
            ]
            .spacing(6)
            .into()
        }

        AuthType::AwsV4 => {
            use crate::message::AuthField as F;
            column![
                auth_field_input(
                    settings,
                    "Access Key",
                    "Access key ID",
                    tab,
                    F::AwsAccessKeyId,
                    false,
                ),
                auth_field_input(
                    settings,
                    "Secret Key",
                    "Secret access key",
                    tab,
                    F::AwsSecretAccessKey,
                    true,
                ),
                auth_field_input(
                    settings,
                    "Session Token",
                    "Session token",
                    tab,
                    F::AwsSessionToken,
                    true,
                ),
                auth_field_input(
                    settings,
                    "Service",
                    "e.g. execute-api",
                    tab,
                    F::AwsService,
                    false
                ),
                auth_field_input(
                    settings,
                    "Region",
                    "e.g. us-east-1",
                    tab,
                    F::AwsRegion,
                    false
                ),
                auth_field_input(
                    settings,
                    "Profile Name",
                    "Profile in ~/.aws/credentials",
                    tab,
                    F::AwsProfileName,
                    false,
                ),
                hint("Signs the request with AWS Signature Version 4 when sent"),
            ]
            .spacing(6)
            .into()
        }

        AuthType::OAuth1 => {
            use crate::message::AuthField as F;
            let method = if tab.oauth1_signature_method.is_empty() {
                "HMAC-SHA1"
            } else {
                &tab.oauth1_signature_method
            };
            let placement = if tab.oauth1_placement.is_empty() {
                "header"
            } else {
                &tab.oauth1_placement
            };
            let mut fields = column![
                auth_field_input(
                    settings,
                    "Consumer Key",
                    "Consumer key",
                    tab,
                    F::Oauth1ConsumerKey,
                    false,
                ),
                auth_field_input(
                    settings,
                    "Consumer Secret",
                    "Consumer secret",
                    tab,
                    F::Oauth1ConsumerSecret,
                    true,
                ),
                auth_field_input(
                    settings,
                    "Access Token",
                    "Access token",
                    tab,
                    F::Oauth1AccessToken,
                    true,
                ),
                auth_field_input(
                    settings,
                    "Token Secret",
                    "Access token secret",
                    tab,
                    F::Oauth1AccessTokenSecret,
                    true,
                ),
                auth_field_input(
                    settings,
                    "Callback URL",
                    "Callback URL",
                    tab,
                    F::Oauth1CallbackUrl,
                    false,
                ),
                auth_field_input(
                    settings,
                    "Verifier",
                    "Verifier",
                    tab,
                    F::Oauth1Verifier,
                    false
                ),
                picker_row(
                    "Signature Method",
                    OAUTH1_METHODS,
                    method,
                    F::Oauth1SignatureMethod
                ),
            ]
            .spacing(6);
            if method.starts_with("RSA") {
                fields = fields
                        .push(picker_row(
                            "Private Key Type",
                            OAUTH1_PRIVATE_KEY_TYPES,
                            if tab.oauth1_private_key_type.is_empty() {
                                "text"
                            } else {
                                &tab.oauth1_private_key_type
                            },
                            F::Oauth1PrivateKeyType,
                        ))
                        .push(auth_field_input(
                            settings,
                            "Private Key",
                            "Private key (kept for round-trip; RSA signing is not sent yet)",
                            tab,
                            F::Oauth1PrivateKey,
                            true,
                        ))
                        .push(hint(
                            "RSA signature methods are stored but not signed yet; pick an HMAC method to send",
                        ));
            }
            fields
                .push(auth_field_input(
                    settings,
                    "Timestamp",
                    "Leave empty for now",
                    tab,
                    F::Oauth1Timestamp,
                    false,
                ))
                .push(auth_field_input(
                    settings,
                    "Nonce",
                    "Leave empty to generate",
                    tab,
                    F::Oauth1Nonce,
                    false,
                ))
                .push(auth_field_input(
                    settings,
                    "Version",
                    "1.0",
                    tab,
                    F::Oauth1Version,
                    false,
                ))
                .push(auth_field_input(
                    settings,
                    "Realm",
                    "Realm",
                    tab,
                    F::Oauth1Realm,
                    false,
                ))
                .push(picker_row(
                    "Placement",
                    OAUTH1_PLACEMENTS,
                    placement,
                    F::Oauth1Placement,
                ))
                .push(
                    row![
                        field_label("Include Body Hash"),
                        iced::widget::checkbox(tab.oauth1_include_body_hash)
                            .on_toggle(|on| {
                                Message::Request(RequestMsg::AuthFieldChanged(
                                    F::OAuth1IncludeBodyHash,
                                    on.to_string(),
                                ))
                            })
                            .size(16),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                )
                .push(hint("Signs the request with OAuth 1.0 when sent"))
                .into()
        }

        AuthType::None => no_auth(),
    };

    let mut col = column![type_picker, fields].spacing(10);
    if !active_auth_extensions.is_empty() {
        use crate::message::SidebarMsg;
        use crate::ui::components::button as btn;
        let req_key = request_key.to_owned();
        let mut choices = row![
            btn::button(
                t,
                "All active",
                if selected_auth_extension.is_none() {
                    btn::Variant::Secondary
                } else {
                    btn::Variant::Ghost
                },
                btn::Size::Compact,
            )
            .on_press(Message::Sidebar(SidebarMsg::ExtensionRequestAuthChanged {
                request_key: req_key.clone(),
                selection: None,
            })),
            btn::button(
                t,
                "None (skip)",
                if selected_auth_extension == Some("none") {
                    btn::Variant::Secondary
                } else {
                    btn::Variant::Ghost
                },
                btn::Size::Compact,
            )
            .on_press(Message::Sidebar(SidebarMsg::ExtensionRequestAuthChanged {
                request_key: req_key.clone(),
                selection: Some("none".to_owned()),
            })),
        ]
        .spacing(6);
        for (ext_id, ext_name) in active_auth_extensions {
            let active = selected_auth_extension == Some(ext_id.as_str());
            choices = choices.push(
                btn::button(
                    t,
                    ext_name.clone(),
                    if active {
                        btn::Variant::Secondary
                    } else {
                        btn::Variant::Ghost
                    },
                    btn::Size::Compact,
                )
                .on_press(Message::Sidebar(
                    SidebarMsg::ExtensionRequestAuthChanged {
                        request_key: req_key.clone(),
                        selection: Some(ext_id.clone()),
                    },
                )),
            );
        }
        col = col.push(
            column![
                text("Signing Extensions").size(TEXT_SM).color(t.text_muted),
                choices,
            ]
            .spacing(4),
        );
    }

    // OAuth1/OAuth2/AWS field lists are taller than the pane: the
    // whole auth form scrolls, as in Bruno/Postman, instead of
    // clipping the fields below the fold.
    crate::ui::components::scroll::visible(t, container(col).padding([12, 14]).width(Length::Fill))
        .height(Length::Fill)
        .into()
}

/// How the `OAuth2` action buttons lay out at `width` (the auth
/// column's inner width): `(buttons per row, keep the label-column
/// indent)`. One row only when all four fit beside the indent; two
/// per row in a normal pane; the indent drops before the buttons
/// would clip in the narrowest pane, and a single column below that.
fn action_layout(width: f32, count: usize) -> (usize, bool) {
    if count <= 4 && width >= 680.0 {
        (count.max(1), true)
    } else if width >= 430.0 {
        (2, true)
    } else if width >= 270.0 {
        (2, false)
    } else {
        (1, false)
    }
}

/// The `OAuth2` action buttons, wrapped into rows that fit the pane:
/// a plain `row!` never wraps, so four buttons beside the label
/// indent overflowed a normal pane and clipped the last one.
fn action_rows(actions: Vec<(&'static str, Option<Message>)>) -> Element<'static, Message> {
    iced::widget::responsive(move |size| {
        let (per_row, indent) = action_layout(size.width, actions.len());
        let mut rows = column![].spacing(6);
        for chunk in actions.chunks(per_row) {
            let mut row = row![].spacing(8).align_y(Alignment::Center);
            if indent {
                row = row.push(Space::new().width(LABEL_WIDTH));
            }
            for (label, message) in chunk {
                row = row.push(
                    button(text(*label).size(TEXT_SM))
                        .on_press_maybe(message.clone())
                        .style(styles::ghost_button)
                        .padding([5, 10]),
                );
            }
            rows = rows.push(row);
        }
        rows.into()
    })
    .width(Length::Fill)
    .height(Length::Shrink)
    .into()
}

/// One line under the Access Token field: whether a token is held,
/// whether a refresh token backs it, and when it expires.
fn token_status(tab: &RequestTabState) -> Element<'static, Message> {
    let now = nyawit_core::time::now_epoch_seconds();
    let message = if tab.oauth_access_token.trim().is_empty() {
        if tab.oauth_refresh_token.is_empty() {
            "No access token yet".to_owned()
        } else {
            "No access token; a refresh token is stored and will renew on send".to_owned()
        }
    } else {
        let refresh = if tab.oauth_refresh_token.is_empty() {
            "no refresh token"
        } else {
            "refresh token stored"
        };
        match tab.oauth_expires_at {
            Some(expires_at) if expires_at <= now => {
                format!("Access token expired ({refresh}); it refreshes on send")
            }
            Some(expires_at) => {
                let when = chrono::DateTime::from_timestamp(
                    i64::try_from(expires_at).unwrap_or(i64::MAX),
                    0,
                )
                .map_or_else(
                    || "an unknown time".to_owned(),
                    |then| then.format("%Y-%m-%d %H:%M UTC").to_string(),
                );
                format!("Access token set, expires {when} ({refresh})")
            }
            None => format!("Access token set, no expiry known ({refresh})"),
        }
    };
    row![
        Space::new().width(LABEL_WIDTH),
        text(message)
            .size(TEXT_CAPTION)
            .color(Palette::text_subtle()),
    ]
    .spacing(8)
    .into()
}

/// The device-flow prompt: the user code big and monospaced, and where
/// to enter it, shown while the poll runs.
fn device_prompt(prompt: &crate::state::tabs::OAuthDevicePrompt) -> Element<'static, Message> {
    let link = prompt
        .verification_uri_complete
        .as_deref()
        .filter(|uri| !uri.is_empty())
        .unwrap_or(&prompt.verification_uri);
    row![
        Space::new().width(LABEL_WIDTH),
        container(
            column![
                text("Enter this code to approve the sign-in")
                    .size(TEXT_CAPTION)
                    .color(Palette::text_muted()),
                text(prompt.user_code.clone())
                    .size(TEXT_LG)
                    .font(MONO)
                    .color(Palette::text()),
                text(link.to_owned())
                    .size(TEXT_CAPTION)
                    .color(Palette::text_subtle()),
            ]
            .spacing(4),
        )
        .padding([10, 12])
        .style(styles::chip),
    ]
    .spacing(8)
    .into()
}

/// One enterprise-auth field: the same hover-aware input as every
/// other auth field, edited through `AuthFieldChanged`.
fn auth_field_input<'a>(
    settings: &VariableSettings,
    label: &'static str,
    placeholder: &'static str,
    tab: &'a RequestTabState,
    field: crate::message::AuthField,
    secure: bool,
) -> Element<'a, Message> {
    labeled_input_secure(
        settings,
        label,
        placeholder,
        tab.auth_field(field),
        secure,
        move |s| Message::Request(RequestMsg::AuthFieldChanged(field, s)),
    )
}

/// A labelled pick list over `list`, writing the picked id into an
/// enterprise-auth `field`.
fn picker_row(
    label: &'static str,
    list: &'static [Choice],
    current: &str,
    field: crate::message::AuthField,
) -> Element<'static, Message> {
    row![
        field_label(label),
        container(
            pick_list(list, choice(list, current), move |c: Choice| {
                Message::Request(RequestMsg::AuthFieldChanged(field, c.id.to_owned()))
            })
            .text_size(TEXT_SM)
            .padding([5, 10])
            .style(styles::pick_list)
            .width(Length::Fill),
        )
        .width(Length::Fill),
    ]
    .spacing(8)
    .align_y(Alignment::Center)
    .into()
}

/// The "No Auth" state: a short explanation instead of a blank panel.
fn no_auth() -> Element<'static, Message> {
    container(
        column![
            icons::lock().size(20).color(Palette::text_subtle()),
            Space::new().height(crate::ui::theme::SPACE_XS),
            text(crate::i18n::tr("This request does not use authorization"))
                .size(TEXT_MD)
                .color(Palette::text_muted()),
            text(crate::i18n::tr("Pick a type above to add a bearer token, basic or digest auth, an API key, OAuth, AWS SigV4, NTLM, a signed JWT or a cookie."))
                .size(TEXT_CAPTION)
                .color(Palette::text_subtle())
                .align_x(Alignment::Center),
        ]
        .spacing(4)
        .max_width(420)
        .align_x(Alignment::Center),
    )
    .padding([24, 8])
    .center_x(Length::Fill)
    .into()
}

fn field_label(label: &'static str) -> Element<'static, Message> {
    text(crate::i18n::tr(label))
        .size(TEXT_SM)
        .color(Palette::text_muted())
        .width(LABEL_WIDTH)
        .into()
}

fn hint(message: &'static str) -> Element<'static, Message> {
    row![
        Space::new().width(LABEL_WIDTH),
        text(crate::i18n::tr(message))
            .size(TEXT_CAPTION)
            .color(Palette::text_subtle()),
    ]
    .spacing(8)
    .into()
}

fn labeled_input<'a>(
    settings: &VariableSettings,
    label: &'static str,
    placeholder: &'static str,
    value: &'a str,
    on_input: impl Fn(String) -> Message + Copy + 'a,
) -> Element<'a, Message> {
    labeled_input_secure(settings, label, placeholder, value, false, on_input)
}

fn labeled_input_secure<'a>(
    settings: &VariableSettings,
    label: &'static str,
    placeholder: &'static str,
    value: &'a str,
    secure: bool,
    on_input: impl Fn(String) -> Message + Copy + 'a,
) -> Element<'a, Message> {
    let input = text_input(crate::i18n::tr(placeholder), value)
        .on_input(on_input)
        .on_paste(move |s| on_input(s).pasted())
        .secure(secure)
        .size(TEXT_SM)
        .padding([6, 10])
        .width(Length::Fill)
        .style(styles::field_input);
    // A masked field stays masked: colouring its spans would redraw
    // the literal text the mask exists to hide, so hover maps over
    // the mask bullets instead.
    let padding = iced::Padding {
        top: 6.0,
        right: 10.0,
        bottom: 6.0,
        left: 10.0,
    };
    let field: Element<'a, Message> = if secure {
        variables::secure_input(
            input,
            value,
            UI_FONT,
            TEXT_SM,
            padding,
            settings,
            variables::hover_message,
        )
    } else {
        variables::input(
            input,
            value,
            UI_FONT,
            TEXT_SM,
            padding,
            settings,
            variables::hover_message,
        )
    };
    row![field_label(label), field]
        .spacing(8)
        .align_y(Alignment::Center)
        .into()
}

#[cfg(test)]
mod tests {
    use super::{AUTH_TYPES, KEY_LOCATIONS, OAUTH2_GRANTS, action_layout};

    /// The pick list hands `Choice::id` to the parsers; every id must round-
    /// trip, or picking an entry would silently select something else.
    #[test]
    fn every_choice_id_round_trips_through_the_parsers() {
        for c in AUTH_TYPES {
            let parsed: crate::domain::request::AuthType = c.id.parse().unwrap();
            assert_eq!(parsed.as_str(), c.id, "{}", c.label);
        }
        assert!(
            OAUTH2_GRANTS.iter().any(|c| c.id == "device_code"),
            "the device grant is offered"
        );
        // Default pane (520 - padding), narrowest pane (320 -
        // padding), and a wide pane: buttons wrap, never clip.
        assert_eq!(action_layout(492.0, 4), (2, true));
        assert_eq!(action_layout(292.0, 4), (2, false));
        assert_eq!(action_layout(772.0, 4), (4, true));
        assert_eq!(action_layout(772.0, 5), (2, true));
        assert_eq!(action_layout(200.0, 4), (1, false));
        for c in KEY_LOCATIONS {
            let parsed: crate::domain::request::ApiKeyLocation = c.id.parse().unwrap();
            assert_eq!(parsed.as_str(), c.id, "{}", c.label);
        }
    }
}
