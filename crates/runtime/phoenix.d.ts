// Types for the `phoenix` object every plugin bundle receives.

declare namespace Phoenix {
  /// Partial user structure, resources/user. `public_flags` is User Flags.
  interface User {
    id: string;
    username: string;
    discriminator: string;
    global_name?: string | null;
    avatar: string | null;
    avatar_decoration_data?: AvatarDecorationData | null;
    collectibles?: Collectibles | null;
    display_name_styles?: DisplayNameStyle | null;
    primary_guild?: PrimaryGuild | null;
    bot?: boolean;
    system?: boolean;
    banner?: string | null;
    accent_color?: number | null;
    public_flags?: number;
  }

  /// The signed-in user as Phoenix cached it, resources/user#user-object with the private fields.
  interface CurrentUser extends User {
    email?: string | null;
    verified?: boolean;
    mfa_enabled?: boolean;
    premium_type?: number;
    flags?: number;
    locale?: string;
    nsfw_allowed?: boolean | null;
    age_verification_status?: number;
  }

  /// `expires_at` is a Unix timestamp, not ISO.
  interface AvatarDecorationData {
    asset: string;
    sku_id: string;
    expires_at: number | null;
  }

  interface Collectibles {
    nameplate: NameplateData | null;
  }

  interface NameplateData {
    asset: string;
    sku_id: string;
    label: string;
    palette: string;
    expires_at: number | null;
  }

  /// `font_id` is Display Name Font, `effect_id` is Display Name Effect.
  interface DisplayNameStyle {
    font_id: number;
    effect_id: number;
    colors: number[];
  }

  interface PrimaryGuild {
    identity_enabled: boolean | null;
    identity_guild_id: string | null;
    tag: string | null;
    badge: string | null;
  }

  /// `flags` is Guild Member Flags.
  interface GuildMember {
    user: User;
    nick?: string | null;
    avatar?: string | null;
    avatar_decoration_data?: AvatarDecorationData | null;
    collectibles?: Collectibles | null;
    display_name_styles?: DisplayNameStyle | null;
    banner?: string | null;
    bio?: string | null;
    roles: string[];
    joined_at: string;
    premium_since?: string | null;
    deaf?: boolean;
    mute?: boolean;
    pending?: boolean;
    communication_disabled_until?: string | null;
    unusual_dm_activity_until?: string | null;
    flags: number;
    permissions?: string;
  }

  type PartialGuildMember = Omit<GuildMember, "user">;

  interface MentionedUser extends User {
    member?: PartialGuildMember;
  }

  /// `name` is null for deleted custom emoji, though the docs type it as string.
  interface Emoji {
    id: string | null;
    name: string | null;
    roles?: string[];
    user?: User;
    require_colons?: boolean;
    managed?: boolean;
    animated?: boolean;
    available?: boolean;
    version?: string;
  }

  type PartialEmoji = Pick<Emoji, "id" | "name"> & Partial<Emoji>;

  /// `color` is deprecated in favor of `colors`.
  interface Role {
    id: string;
    name: string;
    description: string | null;
    color: number;
    colors: RoleColors;
    hoist: boolean;
    icon?: string | null;
    unicode_emoji?: string | null;
    position: number;
    permissions: string;
    managed: boolean;
    mentionable: boolean;
    flags?: number;
    tags?: RoleTags;
    version?: string;
  }

  interface RoleColors {
    primary_color: number;
    secondary_color: number | null;
    tertiary_color: number | null;
  }

  /// The `null` fields are flags, present when true and absent when false.
  interface RoleTags {
    bot_id?: string;
    integration_id?: string;
    premium_subscriber?: null;
    subscription_listing_id?: string;
    available_for_purchase?: null;
    guild_connections?: null;
  }

  /// `type` is Sticker Types, `format_type` is Sticker Format Types.
  interface Sticker {
    id: string;
    pack_id?: string;
    name: string;
    description: string | null;
    tags: string;
    type: number;
    format_type: number;
    available?: boolean;
    guild_id?: string;
    user?: User;
    sort_value?: number;
    version?: string;
  }

  interface StickerItem {
    id: string;
    name: string;
    format_type: number;
  }

  interface SoundboardSound {
    sound_id: string;
    name: string;
    volume: number;
    emoji_id: string | null;
    emoji_name: string | null;
    guild_id?: string;
    available: boolean;
    user?: User;
    user_id?: string;
  }

  /// `flags` is Attachment Flags.
  interface Attachment {
    id: string;
    filename: string;
    title?: string;
    description?: string;
    content_type?: string;
    size: number;
    url: string;
    proxy_url: string;
    height?: number | null;
    width?: number | null;
    content_scan_version?: number;
    placeholder_version?: number;
    placeholder?: string;
    ephemeral?: boolean;
    duration_secs?: number;
    waveform?: string;
    flags?: number;
    is_clip?: boolean;
    is_thumbnail?: boolean;
    is_remix?: boolean;
    is_spoiler?: boolean;
    clip_created_at?: string;
    clip_participants?: User[];
    application?: PartialApplication | null;
  }

  /// Narrowed from the partial application structure on resources/application.
  interface PartialApplication {
    id: string;
    name: string;
    description: string;
    icon: string | null;
    cover_image?: string;
    splash?: string;
    type: number | null;
    flags: number;
    [key: string]: unknown;
  }

  /// `type` is Embed Type, `flags` is Embed Flags.
  interface Embed {
    title?: string;
    type?: string;
    description?: string;
    url?: string;
    timestamp?: string;
    color?: number;
    footer?: EmbedFooter;
    image?: EmbedMedia;
    thumbnail?: EmbedMedia;
    video?: EmbedMedia;
    provider?: EmbedProvider;
    author?: EmbedAuthor;
    fields?: EmbedField[];
    reference_id?: string;
    content_scan_version?: number;
    flags?: number;
  }

  /// `flags` is Attachment Flags.
  interface EmbedMedia {
    url: string;
    proxy_url?: string;
    height?: number;
    width?: number;
    flags?: number;
    description?: string;
    content_type?: string;
    content_scan_metadata?: ContentScanMetadata;
    placeholder_version?: number;
    placeholder?: string;
  }

  interface EmbedProvider {
    name?: string;
    url?: string;
  }

  interface EmbedAuthor {
    name: string;
    url?: string;
    icon_url?: string;
    proxy_icon_url?: string;
  }

  interface EmbedFooter {
    text: string;
    icon_url?: string;
    proxy_icon_url?: string;
  }

  interface EmbedField {
    name: string;
    value: string;
    inline?: boolean;
  }

  /// `flags` is Content Scan Flags.
  interface ContentScanMetadata {
    flags: number;
    version: number;
  }

  interface Reaction {
    count: number;
    count_details: ReactionCountDetails;
    me: boolean;
    me_burst: boolean;
    emoji: PartialEmoji;
    burst_colors: string[];
  }

  interface ReactionCountDetails {
    normal: number;
    burst: number;
  }

  /// `type` is Activity Action Type on resources/presence.
  interface MessageActivity {
    type: number;
    party_id?: string;
    name_override?: string;
    icon_override?: string;
  }

  interface MessageCall {
    participants: string[];
    ended_timestamp: string | null;
  }

  /// `type` is Interaction Type, `command_type` is Application Command Type.
  interface MessageInteractionMetadata {
    id: string;
    type: number;
    name?: string;
    command_type?: number;
    ephemerality_reason?: number;
    user: User;
    authorizing_integration_owners: Record<string, string>;
    original_response_message_id?: string;
    interacted_message_id?: string;
    triggering_interaction_metadata?: MessageInteractionMetadata;
    target_user?: User;
    target_message_id?: string;
  }

  interface MessageInteraction {
    id: string;
    type: number;
    name: string;
    user: User;
  }

  interface MessageRoleSubscription {
    role_subscription_listing_id: string;
    tier_name: string;
    total_months_subscribed: number;
    is_renewal: boolean;
  }

  /// `type` is Message Purchase Notification Type.
  interface MessagePurchaseNotification {
    type: number;
    guild_product_purchase: GuildProductPurchase | null;
  }

  interface GuildProductPurchase {
    listing_id: string;
    product_name: string;
  }

  interface MessageGiftInfo {
    emoji?: PartialEmoji;
    sound?: { id: string };
  }

  /// `type` is Message Reference Type, 0 for replies and 1 for forwards.
  interface MessageReference {
    type?: number;
    message_id?: string;
    channel_id: string;
    guild_id?: string;
  }

  interface MessageSnapshot {
    message: SnapshotMessage;
  }

  interface SnapshotMessage {
    content: string;
    timestamp: string;
    edited_timestamp: string | null;
    mentions: User[];
    mention_roles: string[];
    attachments: Attachment[];
    embeds: Embed[];
    type: number;
    flags: number;
    components?: Component[];
    resolved?: ResolvedData;
    sticker_items?: StickerItem[];
    soundboard_sounds?: SoundboardSound[];
  }

  /// `layout_type` is Poll Layout Type.
  interface Poll {
    question: PollMedia;
    answers: PollAnswer[];
    expiry: string | null;
    allow_multiselect: boolean;
    layout_type: number;
    results?: PollResults;
  }

  interface PollMedia {
    text?: string;
    emoji?: PartialEmoji;
  }

  interface PollAnswer {
    answer_id: number;
    poll_media: PollMedia;
  }

  interface PollResults {
    is_finalized: boolean;
    answer_counts: PollAnswerCount[];
  }

  interface PollAnswerCount {
    id: number;
    count: number;
    me_voted: boolean;
  }

  /// `type` is Potion Type.
  interface Potion {
    used_by: string;
    type: number;
    emoji: PartialEmoji[];
    created_at: string;
  }

  /// `base_theme` is Theme on resources/user-settings-proto.
  interface SharedClientTheme {
    colors: string[];
    gradient_angle: number;
    base_mix: number;
    base_theme?: number | null;
  }

  /// `type` is Application Type on resources/application.
  interface IntegrationApplication {
    id: string;
    name: string;
    description: string;
    icon: string | null;
    cover_image?: string;
    splash?: string;
    type: number | null;
    primary_sku_id?: string;
    bot?: User;
    deeplink_uri?: string | null;
    third_party_skus?: ApplicationSku[];
    role_connections_verification_url?: string | null;
    connection_entrypoint_url?: string;
    is_verified: boolean;
    is_discoverable: boolean;
    is_monetized: boolean;
    parent_id?: string;
  }

  /// Application SKU object, resources/game.
  interface ApplicationSku {
    id: string | null;
    sku: string | null;
    distributor: string;
  }

  /// `type` is Channel Type, `flags` is Channel Flags.
  interface Channel {
    id: string;
    type: number;
    guild_id?: string;
    position?: number;
    permission_overwrites?: PermissionOverwrite[];
    name?: string | null;
    topic?: string | null;
    nsfw?: boolean;
    last_message_id?: string | null;
    last_pin_timestamp?: string | null;
    bitrate?: number;
    user_limit?: number;
    rate_limit_per_user?: number;
    recipients?: User[];
    recipient_flags?: number;
    icon?: string | null;
    nicks?: ChannelNick[];
    managed?: boolean;
    blocked_user_warning_dismissed?: boolean;
    safety_warnings?: SafetyWarning[];
    application_id?: string;
    owner_id?: string;
    owner?: GuildMember | null;
    parent_id?: string | null;
    rtc_region?: string | null;
    video_quality_mode?: number;
    total_message_sent?: number;
    message_count?: number;
    member_count?: number;
    member_ids_preview?: string[];
    thread_metadata?: ThreadMetadata;
    member?: ThreadMember;
    default_auto_archive_duration?: number | null;
    default_thread_rate_limit_per_user?: number;
    permissions?: string;
    flags?: number;
    available_tags?: ForumTag[];
    applied_tags?: string[];
    default_reaction_emoji?: DefaultReaction | null;
    default_forum_layout?: number;
    default_sort_order?: number | null;
    default_tag_setting?: string;
    icon_emoji?: IconEmoji | null;
    theme_color?: number | null;
    is_message_request?: boolean;
    is_message_request_timestamp?: string | null;
    is_spam?: boolean;
    status?: string | null;
    hd_streaming_until?: string | null;
    hd_streaming_buyer_id?: string | null;
    linked_lobby?: LinkedLobby | null;
    is_linkable?: boolean;
    is_viewable_and_writeable_by_all_members?: boolean;
    template?: string;
    version?: string;
  }

  interface PartialChannel {
    id: string;
    type: number;
    name: string | null;
    recipients?: User[];
    icon?: string | null;
    guild_id?: string | null;
  }

  /// `type` is Permission Overwrite Type, 0 for role and 1 for member.
  interface PermissionOverwrite {
    id: string;
    type: number;
    allow: string;
    deny: string;
  }

  interface ChannelNick {
    id: string;
    nick: string;
  }

  /// `type` is Safety Warning Type.
  interface SafetyWarning {
    id: string;
    type: number;
    expiry: string;
    dismiss_timestamp: string | null;
  }

  interface ThreadMetadata {
    archived: boolean;
    auto_archive_duration: number;
    archive_timestamp: string;
    locked: boolean;
    invitable?: boolean;
    create_timestamp?: string | null;
  }

  /// `flags` is Thread Member Flags.
  interface ThreadMember {
    id?: string;
    user_id?: string;
    join_timestamp: string;
    flags: number;
    muted?: boolean;
    mute_config?: MuteConfig | null;
    member?: GuildMember;
  }

  interface MuteConfig {
    end_time?: string | null;
    selected_time_window?: number;
  }

  interface ForumTag {
    id: string;
    name: string;
    moderated: boolean;
    emoji_id: string | null;
    emoji_name: string | null;
  }

  interface DefaultReaction {
    emoji_id: string | null;
    emoji_name: string | null;
  }

  interface IconEmoji {
    id: string | null;
    name: string | null;
  }

  interface LinkedLobby {
    application_id: string;
    lobby_id: string;
    linked_by: string;
    linked_at: string;
    require_application_authorization: boolean;
  }

  /// Resolved data object, interactions/receiving-and-responding. Maps are keyed by snowflake.
  interface ResolvedData {
    users?: Record<string, User>;
    members?: Record<string, Omit<GuildMember, "user" | "deaf" | "mute">>;
    roles?: Record<string, Role>;
    channels?: Record<
      string,
      Omit<Channel, "permission_overwrites" | "recipients" | "icon" | "application_id" | "managed" | "member">
    >;
    messages?: Record<string, Message>;
    attachments?: Record<string, Attachment>;
  }

  /// Message components from resources/components. Modal-only types are left out.
  type Component =
    | ActionRow
    | Button
    | StringSelect
    | UserSelect
    | RoleSelect
    | MentionableSelect
    | ChannelSelect
    | Section
    | TextDisplay
    | Thumbnail
    | MediaGallery
    | FileComponent
    | Separator
    | ContentInventoryEntryComponent
    | Container
    | CheckpointCard;

  interface ActionRow {
    type: 1;
    id?: number;
    components: Component[];
  }

  /// `style` is Button Style. The docs mark `custom_id` required, but link and premium buttons omit it.
  interface Button {
    type: 2;
    id?: number;
    style: number;
    label?: string;
    emoji?: PartialEmoji;
    custom_id?: string;
    sku_id?: string;
    url?: string;
    disabled?: boolean;
  }

  interface SelectBase {
    id?: number;
    custom_id: string;
    placeholder?: string;
    min_values?: number;
    max_values?: number;
    required?: boolean;
    disabled?: boolean;
  }

  interface StringSelect extends SelectBase {
    type: 3;
    options: SelectOption[];
  }

  interface SelectOption {
    label: string;
    value: string;
    description?: string;
    emoji?: PartialEmoji;
    default?: boolean;
  }

  interface UserSelect extends SelectBase {
    type: 5;
    default_values?: SelectDefaultValue[];
  }

  interface RoleSelect extends SelectBase {
    type: 6;
    default_values?: SelectDefaultValue[];
  }

  interface MentionableSelect extends SelectBase {
    type: 7;
    default_values?: SelectDefaultValue[];
  }

  /// `channel_types` is Channel Type.
  interface ChannelSelect extends SelectBase {
    type: 8;
    channel_types?: number[];
    default_values?: SelectDefaultValue[];
  }

  interface SelectDefaultValue {
    id: string;
    type: string;
  }

  interface Section {
    type: 9;
    id?: number;
    components: TextDisplay[];
    accessory: Thumbnail | Button;
  }

  interface TextDisplay {
    type: 10;
    id?: number;
    content: string;
  }

  interface Thumbnail {
    type: 11;
    id?: number;
    media: UnfurledMediaItem;
    description?: string | null;
    spoiler?: boolean;
  }

  interface MediaGallery {
    type: 12;
    id?: number;
    items: MediaGalleryItem[];
  }

  interface MediaGalleryItem {
    media: UnfurledMediaItem;
    description?: string | null;
    spoiler?: boolean;
  }

  interface FileComponent {
    type: 13;
    id?: number;
    file: UnfurledMediaItem;
    spoiler?: boolean;
    name: string;
    size: number;
  }

  /// `spacing` is Separator Spacing Type.
  interface Separator {
    type: 14;
    id?: number;
    divider?: boolean;
    spacing?: number;
  }

  /// The entry is left untyped, see Content Inventory Entry Object on resources/components.
  interface ContentInventoryEntryComponent {
    type: 16;
    id?: number;
    content_inventory_entry: Record<string, unknown>;
  }

  interface Container {
    type: 17;
    id?: number;
    components: Component[];
    accent_color?: number | null;
    spoiler?: boolean;
  }

  /// The data is left untyped, see Checkpoint Data Structure on resources/components.
  interface CheckpointCard {
    type: 20;
    id?: number;
    checkpoint_data: Record<string, unknown>;
  }

  /// `flags` is Attachment Flags, `loading_state` is Unfurled Media Item Loading State.
  interface UnfurledMediaItem {
    id?: string;
    url: string;
    proxy_url?: string;
    height?: number | null;
    width?: number | null;
    flags?: number;
    content_type?: string;
    content_scan_metadata?: ContentScanMetadata;
    placeholder_version?: number;
    placeholder?: string;
    loading_state?: number;
    attachment_id?: string;
  }

  /// Message object, resources/message. `type` is Message Type, `flags` is Message Flags.
  interface Message {
    id: string;
    channel_id: string;
    lobby_id?: string;
    author: User;
    content: string;
    timestamp: string;
    edited_timestamp: string | null;
    tts: boolean;
    mention_everyone: boolean;
    mentions: User[];
    mention_roles: string[];
    mention_channels?: PartialChannel[];
    attachments: Attachment[];
    embeds: Embed[];
    reactions?: Reaction[];
    nonce?: number | string;
    pinned: boolean;
    webhook_id?: string;
    type: number;
    activity?: MessageActivity;
    application?: IntegrationApplication;
    application_id?: string;
    flags: number;
    message_reference?: MessageReference;
    referenced_message?: Message | null;
    message_snapshots?: MessageSnapshot[];
    call?: MessageCall;
    interaction?: MessageInteraction;
    interaction_metadata?: MessageInteractionMetadata;
    resolved?: ResolvedData;
    thread?: Channel;
    role_subscription_data?: MessageRoleSubscription;
    purchase_notification?: MessagePurchaseNotification;
    gift_info?: MessageGiftInfo;
    components: Component[];
    sticker_items?: StickerItem[];
    stickers?: Sticker[];
    poll?: Poll;
    changelog_id?: string;
    soundboard_sounds?: SoundboardSound[];
    potions?: Potion[];
    shared_client_theme?: SharedClientTheme;
  }

  /// Message object extra fields, gateway/gateway-events. `channel_type` is Channel Type.
  interface GatewayMessage extends Message {
    channel_type: number;
    guild_id?: string;
    member?: PartialGuildMember;
    mentions: MentionedUser[];
    metadata?: Record<string, string>;
    moderation_metadata?: Record<string, string>;
  }

  interface MessageDelete {
    id: string;
    channel_id: string;
    guild_id?: string;
  }

  /// The parts of a `GUILD_CREATE` guild that plugins read.
  interface GatewayGuild {
    id: string;
    emojis?: Emoji[];
    channels?: Channel[];
  }

  interface GuildEmojisUpdate {
    guild_id: string;
    emojis: Emoji[];
  }

  interface MessageDeleteBulk {
    ids: string[];
    channel_id: string;
    guild_id?: string;
  }

  const sig: unique symbol;

  /// An opaque hook point handed out by the runtime. `P` is the payload its hooks receive.
  interface Sig<P> {
    readonly [sig]: P;
  }

  /// Partial READY, topics/gateway-events#ready. Phoenix applies it outside the registry, so its
  /// `after` hooks run before the app has applied it, and a hook cannot drop it.
  interface Ready {
    v: number;
    user: CurrentUser;
    session_id: string;
  }

  /// Payload types for gateway events, keyed like `phoenix.gateway`.
  interface GatewayPayloads {
    ready: Ready;
    userUpdate: CurrentUser;
    messageCreate: GatewayMessage;
    /// A full message per the docs, with `tts` always false.
    messageUpdate: GatewayMessage;
    messageDelete: MessageDelete;
    messageDeleteBulk: MessageDeleteBulk;
    guildCreate: GatewayGuild;
    guildEmojisUpdate: GuildEmojisUpdate;
  }

  /// Outgoing Voice State Update payload (gateway op 4).
  interface VoiceStateUpdate {
    guild_id: string | null;
    channel_id: string | null;
    self_mute: boolean;
    self_deaf: boolean;
    self_video?: boolean;
    flags?: number;
    preferred_region?: string | null;
    preferred_regions?: string[];
    [key: string]: unknown;
  }

  /// Outgoing gateway `d` payload types by opcode, for `phoenix.gateway.onSend`.
  interface GatewaySendPayloads {
    3: Record<string, unknown>;
    4: VoiceStateUpdate;
  }

  interface GatewaySendApi {
    /// Intercepts outgoing gateway frames for numeric opcode `op` (desktop only).
    /// Receives the frame's `d` payload; return a replacement payload, `false` to
    /// drop the frame, or nothing to pass the (possibly mutated) payload on.
    /// Identify (2) and Resume (6) carry credentials and cannot be hooked. Other opcodes need
    /// `gateway-send` (or `hooks`).
    onSend<Op extends keyof GatewaySendPayloads>(
      op: Op,
      handler: (payload: GatewaySendPayloads[Op]) => GatewaySendPayloads[Op] | false | void
    ): Remover;
    onSend<P = unknown>(
      op: number,
      handler: (payload: P) => P | false | void
    ): Remover;
  }

  /// One handle per entry in the client's gateway registry, read from the
  /// running binary. Events without a payload type here are `Sig<unknown>`, and
  /// any event can be missing from a given build.
  type Gateway = GatewaySendApi & { readonly [E in keyof GatewayPayloads]: Sig<GatewayPayloads[E]> } & {
    readonly [event: string]: Sig<unknown> | undefined;
  };

  interface Hooks<P> {
    /// Runs before the client's handler. Return a payload to replace it, `false` to drop the
    /// event, or nothing to pass the (possibly mutated) payload on. The replacement is
    /// re-serialized with JSON.stringify, so integers above 2^53 lose precision.
    before?(payload: P): P | false | void;
    /// Runs after the client's handler with the payload it saw. `ok` is false when the handler
    /// returned an error.
    after?(payload: P, ok: boolean): void;
  }

  interface Log {
    debug(...args: unknown[]): void;
    info(...args: unknown[]): void;
    warn(...args: unknown[]): void;
    error(...args: unknown[]): void;
  }

  /// Per-plugin JSON storage. `get` sees a change at once; the file is written shortly after, off
  /// the calling thread, coalescing a burst into one write (and on unload). `set` throws, keeping
  /// the old value, when the storage would not serialize to JSON.
  interface Storage {
    get<T = unknown>(key: string): T | undefined;
    set(key: string, value: unknown): void;
    delete(key: string): void;
    keys(): string[];
  }

  interface SpecBase {
    title: string;
    description?: string;
  }

  type SettingSpec =
    /// On or off. The plugin may assign it itself, which skips `onChange`.
    | (SpecBase & { type: "switch"; default?: boolean; onChange?(value: boolean): void })
    | (SpecBase & {
        type: "text";
        default?: string;
        /// Edited over several lines, for lists like one rule per line. Desktop only for now.
        multiline?: boolean;
        onChange?(value: string): void;
      })
    /// Text shown masked, and replaced with `[redacted]` in the plugin's log lines.
    | (SpecBase & { type: "secret"; default?: string; onChange?(value: string): void })
    /// One of a fixed list, shown as rows with a checkmark. Defaults to the first option. The
    /// plugin may assign the setting another option to move the checkmark, which skips `onChange`.
    | (SpecBase & {
        type: "select";
        options: readonly { value: string; label?: string }[];
        default?: string;
        onChange?(value: string): void;
      })
    /// Any number of options from a fixed list, read in the order they're listed. Defaults to none.
    | (SpecBase & {
        type: "multiselect";
        options: readonly { value: string; label?: string }[];
        default?: readonly string[];
        onChange?(value: string[]): void;
      })
    | (SpecBase & { type: "number"; default?: number; onChange?(value: number): void })
    /// A number dragged along a track from `min` to `max` in steps of `step` (default 1), shown
    /// with its current value. The value is always a number clamped and snapped to the step, and a
    /// string saved by an earlier select of the same key reads as that number. `markers` are
    /// values ticked under the track. Defaults to `min`. Builds without a native slider show a
    /// dropdown of the steps instead.
    | (SpecBase & {
        type: "slider";
        min: number;
        max: number;
        step?: number;
        default?: number;
        markers?: readonly number[];
        onChange?(value: number): void;
      })
    | (SpecBase & { type: "button"; onPress(): void })
    /// Read-only text in the plugin's settings. A danger notice is visually emphasized on desktop
    /// and mobile.
    | (SpecBase & { type: "notice"; variant?: "danger" });

  /// The value a setting reads as. Buttons and notices have none.
  type SettingValue<S> = S extends { type: "switch" }
    ? boolean
    : S extends { type: "select"; options: readonly { value: infer V }[] }
      ? V
      : S extends { type: "multiselect"; options: readonly { value: infer V }[] }
      ? V[]
      : S extends { type: "text" | "secret" }
      ? string
      : S extends { type: "number" | "slider" }
        ? number
        : never;

  type SettingValues<S> = {
    readonly [K in keyof S as S[K] extends { type: "button" | "select" | "switch" | "notice" } ? never : K]: SettingValue<S[K]>;
  } & {
    -readonly [K in keyof S as S[K] extends { type: "select" | "switch" } ? K : never]: SettingValue<S[K]>;
  };

  interface Settings {
    /// Shows the settings on the plugin's page in Settings. Each property of the result reads
    /// the user's current choice, so read it when needed instead of caching it. Text and number
    /// fields save when the keyboard's go key is pressed.
    define<const S extends Record<string, SettingSpec>>(schema: S): SettingValues<S>;
    /// Offers to restart Discord once the user leaves FourCord's settings, for a change that
    /// applies only after a restart. A plugin whose every change does sets `restart` in its
    /// manifest instead.
    requestRestart(): void;
    /// Takes back this plugin's restart request, as when a setting is flipped back before the
    /// user leaves.
    cancelRestart(): void;
  }

  /// A channel and its server; `guildId` is null for a DM or when the server isn't cached.
  interface ChannelLocation {
    guildId: string | null;
    channelId: string;
  }

  interface Navigation {
    /// The channel the front window shows, else the one Phoenix saved as selected, or null.
    /// Desktop follows channels with a message box: text channels, threads and DMs.
    current(): ChannelLocation | null;
    /// Runs when the front window shows another channel, as `CHANNEL_SELECT` does on web.
    onChannelSelect(handler: (location: ChannelLocation) => void): Remover;
    /// Whether Phoenix's cache holds `channelId`, like `ChannelStore.hasChannel`.
    channelExists(channelId: string): boolean;
    /// Opens `channelId` in server `guildId` (`null` or `"@me"` for the DMs, `"@favorites"` for
    /// Favorites) in the front window, or the server itself (Home for the DMs) without a channel,
    /// as a `discord://` link does. Phoenix
    /// brings its window to the front. Returns whether the link went out; a second call within
    /// 750 ms is dropped. Throws when an id isn't an id string. Desktop Phoenix on Windows and
    /// Linux.
    transitionToGuild(guildId: string | "@me" | "@favorites" | null, channelId?: string): boolean;
  }

  interface Api {
    /// Holds every hook point with `gateway`, and none without.
    readonly gateway: Gateway;
    /// Observes a hook point after the client handled it.
    on<P>(sig: Sig<P>, listener: (payload: P) => void): void;
    hook<P>(sig: Sig<P>, hooks: Hooks<P>): void;
    /// Feeds `payload` to the client's own handler for `sig`, skipping every plugin. Works only
    /// while a gateway hook runs, and throws elsewhere. Returns whether the handler accepted it.
    dispatch<P>(sig: Sig<P>, payload: Partial<P>): boolean;
    /// Like `dispatch`, for use outside a gateway hook. The payload reaches the client's handler
    /// once for each signed-in account. Desktop hands it to the open gateways right away; on
    /// mobile, before a gateway is open, or where Desktop can't inject frames, it runs just before
    /// the next gateway event the client handles.
    enqueue<P>(sig: Sig<P>, payload: Partial<P>): void;
    /// Present with `messages`.
    readonly messages: Messages;
    /// The raw view tree methods are present with `hooks`. Icon URLs must point at Discord's CDN
    /// without `http`.
    readonly ui: Ui;
    readonly platform: Platform;
    readonly commands: Commands;
    readonly log: Log;
    readonly storage: Storage;
    readonly settings: Settings;
    /// Read-only SQL over Phoenix's own cache (`files/store/<account>/cache.sqlite`), at most
    /// 10000 rows. Arguments bind to `?` as text. Present with `gateway`.
    readonly stores: Stores;
    /// `gateway` permission: the platforms (`client_status`) the gateway last said each user is
    /// on, kept by the runtime from the first frame on, READY's included, so a plugin that starts
    /// later knows them too. Offline users are left out.
    readonly presence?: {
      platforms(userId: string): Record<string, string> | null;
      known(): string[];
    };
    /// Runs when the plugin is turned off, reloaded or removed. Hooks and settings go away on their
    /// own, anything else the plugin started is its to undo here.
    onUnload(cleanup: () => void): void;
    /// Runs with the user id of the signed-in account that came to the front. Desktop Phoenix keeps
    /// every signed-in account connected and a switch only changes which one is shown, so no
    /// `READY` marks it. By then `phoenix.discord` requests go out as the new account. Desktop only.
    onAccountSwitch(handler: (userId: string) => void): void;
    /// The signed-in account in front, or null before Phoenix has one.
    currentUserId(): string | null;
    /// Whether one of Discord's windows is the one in front, so a poller can stand down while
    /// the user is elsewhere. Null where the platform can't tell (desktop Linux and macOS, mobile);
    /// absent on runtimes from before it.
    isForeground?(): boolean | null;
    /// Where the user is, like Discord's `SelectedChannelStore` and `CHANNEL_SELECT`.
    readonly navigation: Navigation;
    /// The interface language FourCord shows, for plugins that show text in both.
    language(): "tr" | "en";
    /// Reaches any host with `http`, and throws without it.
    fetch(url: string, init?: FetchInit): Promise<FetchResponse>;
    /// Resolves after `ms` milliseconds, at most an hour. QuickJS has no `setTimeout`.
    sleep(ms: number): Promise<void>;
    /// Discord's API through the app's own HTTP client, with the app's session headers. Paths are
    /// relative to the API base, like `/users/@me`. Rejects until the app has made a request of its
    /// own. Requests, `me`, `authorize` and interceptors need `discord`.
    readonly discord: Discord;
    /// Raw access to Phoenix's Android host modules (`GuestHost.invoke`). Present with `hooks`.
    readonly bridge: Bridge;
    /// The plugin's own native library. Present with `native` once the user accepted it.
    readonly native?: Native;
    /// Developer tools. Only on the console's own `phoenix` (DevTools console, debug shell
    /// `POST /eval`), never on a plugin's.
    readonly debug?: Debug;
    /// `.theme.css` and `.theme.json` themes, on Desktop Phoenix and on phones.
    readonly themes?: Themes;
    /// Spotify behaviors to turn off, on Desktop Phoenix.
    readonly spotify?: Spotify;
    /// GIF picker behaviors, on Desktop Phoenix (x86-64).
    readonly gifPicker?: GifPicker;
    /// Discord's fonts swapped for installed ones on Desktop Phoenix.
    readonly fonts?: Fonts;
  }

  /// Each method is absent when this build's code for it was not found. The change applies while
  /// any plugin holds it, until the returned function runs.
  interface GifPicker {
    /// The picker opens on Favorites instead of its category grid, once per opening; the back
    /// arrow still leads to the grid. x86-64 desktops only; the redesigned picker layout keeps
    /// its own start.
    openFavoritesFirst?(): Remover;
  }

  /// Each method is absent when this build's code for it was not found. The change applies while
  /// any plugin holds it, until the returned function runs.
  interface Spotify {
    /// Spotify keeps playing after 30 seconds of talking in voice, instead of pausing.
    keepPlayingInVoice?(): Remover;
    /// The Spotify activity stays in your presence while you are idle. Discord's setting for
    /// showing Spotify still applies.
    keepActivityWhenIdle?(): Remover;
  }

  /// Installed font family names, like `"Pretendard"`. An empty or missing one keeps Discord's.
  /// A family the system doesn't have falls back to its UI font. Unloading the plugin that set
  /// them brings back Discord's.
  interface Fonts {
    /// Whether this Discord build's text system could be hooked.
    supported(): boolean;
    /// Installed families by their English name, sorted.
    list(): string[];
    /// `main` replaces gg sans and ABC Ginto, `mono` replaces gg sans mono (code blocks).
    set(fonts: { main?: string; mono?: string }): void;
    clear(): void;
  }

  interface InstalledTheme {
    id: string;
    name: string;
    description?: string;
    authors: string[];
    active: boolean;
  }

  /// A theme sets `--bg-primary`, `--bg-secondary`, `--bg-tertiary`, `--bg-elevated`,
  /// `--accent-color`, `--text-normal`, `--text-muted`, `--ui-border-color`, and `--radius-scale`
  /// in a `.theme.css` or `.theme.json` file. Phones also take Vendetta and Bunny themes and
  /// color every slot a file names, but no `--radius-scale`. Unloading the plugin that applied one
  /// brings back Discord's colors. Desktop also reads `--surface-opacity` / `--surface-opacity-1..4`
  /// and `--border-opacity` (0..1, fading the theme's or Discord's own colors), and for
  /// `--background-image` `--background-dim` (0..1); `--background-fit` is drawn
  /// (cover/contain/fill/none, center as scale-down) on builds where the image's object-fit was
  /// located; `--background-position` and `--background-blur` parse but are not drawn yet. A `var(--param-x)` works in each.
  interface Themes {
    /// Whether this Discord build's renderer could be themed.
    supported(): boolean;
    /// The `*.theme.css` and `*.theme.json` files in the themes folder, by file name.
    list(): InstalledTheme[];
    /// Applies a theme from `list()` and keeps it after a restart until `clear()`, `setCss()`, or
    /// unloading the plugin.
    apply(id: string): void;
    /// Applies stylesheet text, such as a bundled preset. Returns whether it themes anything.
    setCss(css: string): boolean;
    /// Reloads the active theme file applied by this plugin from disk.
    reload(): boolean;
    /// Returns the persisted quick-CSS overlay from `themes.json`.
    quickCss(): string;
    clear(): void;
    /// Opens the themes folder in the file manager. Throws on phones, which have none.
    openThemesDir(): void;
  }

  /// What `plugins/<name>/manifest.ts` exports as default. `web/tools/bundle-plugins.ts` writes it
  /// as the `// @` lines that open the bundle, which the runtime and the site read without running
  /// the plugin. A plugin installed from elsewhere can carry those lines by hand.
  interface Manifest {
    description: string;
    version: string;
    author: string;
    /// Runs on any listed host. Omit to run everywhere. CPU suffixes describe the client process.
    platform?: PluginPlatform | readonly PluginPlatform[];
    /// Stays off until the user turns it on.
    enabled?: false;
    /// Shown on the site before the user installs it.
    warning?: string;
    /// Ships only in dev builds, never on the site or in its updates.
    unlisted?: true;
    /// The oldest FourCord the plugin runs on, in the loader's dotted form like
    /// `2026.11.27`. Updates needing a newer loader wait, and such a copy fails
    /// to load, until Phoenix Unlock updates.
    minFourCord?: string;
    /// Its switch and settings apply only after Discord restarts. Changing either offers a
    /// restart when the user leaves FourCord's settings.
    restart?: true;
    permissions?: Permission[];
  }

  /// What the plugin's `phoenix` object reaches. Anything left out is missing or refused.
  /// - `gateway` every hook point and `stores`.
  /// - `discord` any `phoenix.discord` request or interceptor, made as the user.
  /// - `http` `fetch` to any host, and images and links Discord draws from any host.
  /// - `messages` `phoenix.messages`, which reads and rewrites message and composer text.
  /// - `gateway-send` `gateway.onSend`, which changes or drops the frames the client sends.
  /// - `hooks` `bridge` and the raw view tree, plus everything above.
  /// - `native` `phoenix.native`, which loads the plugin's own native library. Not implied by
  ///   `hooks`: the user accepts it in a warning dialog first, and until then `native` is missing.
  type Permission = "gateway" | "discord" | "http" | "messages" | "gateway-send" | "hooks" | "native";

  type Platform = "android" | "ios" | "windows" | "linux" | "macos";
  type PluginPlatform = "mobile" | "desktop" | Platform
    | `${Platform}-${"x86" | "arm" | "i686" | "x86_64" | "armv7" | "arm64" | "aarch64"}`;

  /// A library exports `int fourcord_native_init(const FourCordApi *api)` (0 on success) and may
  /// export `void fourcord_native_unload(void)`. `api` is `Api` in `crates/runtime/src/native.rs`
  /// (version 1): `u32 version`, `usize context`, then `log`, `hook`, `unhook`, `query`,
  /// `observe_draw`, `redraw`, `index`, `cached`, `cache`, `keep_frames`, `present_again` and
  /// `backdrop` (ask `query("backdrop")` before reading it), each taking `context` first. Hooks
  /// go through FourCord's ShadowHook, so they don't collide with FourCord's own, and come off
  /// when the plugin unloads or reloads, after `unload`. The library stays mapped after that,
  /// and a reload calls `init` again.
  /// A library may also export `int fourcord_native_early(const FourCordApi *api)`: from the next
  /// start on, while its plugin stays on, it runs from FourCord's constructor before Discord's own
  /// code, and the first `load` of such a library asks the user to restart.
  /// On Desktop the debug console's inspection methods (`strings`, `read`, `dis`, ...) are here too.
  interface Native {
    /// Downloads the library for this platform from `url` (https) unless a copy is saved, checks
    /// its SHA-256 against `sha256`, loads it and runs its `init`. Resolves to its id.
    load(url: string, sha256: string): Promise<number>;
    /// Runs export `name`, `void name(const u8 *arg, usize len, void (*reply)(void *slot, const u8
    /// *bytes, usize len), void *slot)`, on the calling thread. Returns what it passed to `reply`.
    call(library: number, name: string, arg?: string): string | undefined;
  }

  interface Debug {
    readonly perf: Perf;
  }

  /// A low-overhead profiler of where native code spends time on plugins and hooks. Off by
  /// default (then each measured point costs one atomic load). Rows: `js entry <file>:<line>`
  /// (every native call into plugin JS, by Rust call site), `[plugin] <callback> [detail]` (one
  /// plugin's render/hook/event callback or storage write), `gateway before|after <EVENT>`,
  /// `js promise jobs`, `layout enter` (FourCord's per-`Div` layout hook), `file write <name>`,
  /// `file write behind <name>` (a storage write on the writer thread).
  /// Times are inclusive: a nested row also counts in the row around it. The debug shell has
  /// the same as `GET /perf[?limit=]` and `POST /perf/{start,stop,reset}`.
  interface Perf {
    /// Clears every row and starts measuring.
    start(): void;
    /// Stops measuring; the rows stay for `report`/`table`.
    stop(): void;
    /// Clears every row, the frame count and the elapsed time.
    reset(): void;
    /// Whether it is measuring.
    running(): boolean;
    /// Up to `limit` rows (all when left out), most total time first.
    report(limit?: number): PerfRow[];
    /// The first `limit` rows (20 when left out) as a text table, with the elapsed time and the
    /// frames drawn (renderer draws, every window).
    table(limit?: number): string;
  }

  interface PerfRow {
    name: string;
    calls: number;
    totalMs: number;
    meanUs: number;
    maxMs: number;
  }

  interface Bridge {
    /// Invokes a native Phoenix host module method by its `hh.jb` numeric IDs (see
    /// `docs/phoenix-356207.md`). Keys in `args` may be numeric `hh.jb` field IDs as strings
    /// (e.g. `"421"`) or known Phoenix prop names.
    invoke(
      moduleId: number,
      methodId: number,
      args?: Record<string, unknown>,
      body?: string
    ): boolean;
  }

  interface AuthorizeOptions {
    clientId: string;
    redirectUri: string;
    /// `["identify"]` by default.
    scopes?: string[];
    /// `"code"` by default.
    responseType?: string;
  }

  interface RequestFilter {
    /// Case-insensitive HTTP method filter (e.g. `"POST"`), checked in Rust.
    method?: string;
    /// Prefix match on the API-relative path (query stripped), checked in Rust.
    pathPrefix?: string;
    /// Suffix match on the API-relative path (query stripped), checked in Rust.
    pathSuffix?: string;
    /// Substring match on the full API-relative path, checked in Rust.
    pathIncludes?: string;
  }

  interface InterceptedRequest {
    readonly method: string;
    /// Path relative to the API base (e.g. `"/channels/123/messages"`).
    readonly path: string;
    /// UTF-8 request body (empty string if none). Session headers are never exposed.
    readonly body: string;
    /// Parses `body` as JSON, or returns `null` if empty/invalid.
    json<T = unknown>(): T | null;
  }

  type RequestHookResult =
    | false
    | { body: string | object }
    | { response: { status?: number; body?: string | object } }
    | void;

  interface InterceptedResponse {
    readonly method: string;
    /// Path relative to the API base (e.g. `"/users/123/profile"`).
    readonly path: string;
    /// HTTP status code (e.g. `200`).
    readonly status: number;
    /// UTF-8 response body.
    readonly body: string;
    /// Parses `body` as JSON, or returns `null` if empty/invalid.
    json<T = unknown>(): T | null;
  }

  type ResponseHookResult = { status?: number; body?: string | object } | void;

  interface Discord {
    /// Opens Discord's own authorize screen for an OAuth2 application. Once the user taps
    /// Authorize, resolves to the redirect URL (`redirectUri?code=…`) for the plugin to fetch
    /// itself; the app shows Discord's "authorized" page instead of opening the redirect, so no
    /// browser is involved. Rejects when the user doesn't authorize within 10 minutes or another
    /// `authorize` starts. The URL holds a credential, so don't log it.
    authorize(options: AuthorizeOptions): Promise<string>;
    /// Intercepts outgoing Discord API calls matching `filter` (evaluated in Rust so non-matching
    /// calls never enter JS). Return `false` to drop the request, `{ body }` to replace its body,
    /// `{ response: { status, body } }` to answer it without sending it (mobile drops it), or
    /// nothing to pass it through unchanged. Dropping a message send or edit marks it failed.
    /// On desktop the result may be a Promise: the request waits for it (without holding a
    /// thread) up to 60s and is dropped after that, and the client's later messages queue behind
    /// it. Mobile sends the request on unchanged while a Promise is pending. No hook sees
    /// requests that carry passwords, MFA codes or login tokens, like `/auth/*`, `/mfa/*` and a
    /// password change.
    onRequest(
      filter: RequestFilter,
      handler: (req: InterceptedRequest) => RequestHookResult | Promise<RequestHookResult>
    ): Remover;
    /// Intercepts incoming Discord API responses matching `filter` (evaluated in Rust so
    /// non-matching replies never enter JS). May return `{ body }` or `{ status, body }` to
    /// change the status too (desktop only: mobile keeps the reply's status), synchronously or as
    /// a Promise; runs off Phoenix's UI thread with a 4s fallback to the original reply. Like
    /// `onRequest`, never sees replies that carry login tokens.
    /// `discord-read` is enough to watch replies; a returned `{ body }` or `{ status }` only takes
    /// effect with `discord-write`.
    onResponse(
      filter: RequestFilter,
      handler: (res: InterceptedResponse) => ResponseHookResult | Promise<ResponseHookResult>
    ): Remover;
    /// The signed-in user from the app's cache, or null before the first login has synced.
    me(): Promise<CurrentUser | null>;
    /// Sends a request on the app's own client and session. Desktop holds every plugin's requests
    /// to a shared budget so they look like a normal client's: 5 at once and one more every 2 s
    /// across all plugins, 3 at once and one more every 4 s per plugin, at most 6 profile
    /// (`/users/{id}/profile`) and member (`/guilds/{id}/members…`) lookups and 10 message
    /// fetches (`GET /channels/{id}/messages…`) a minute. A request over budget waits; one that
    /// would wait over 10 s, or finds 16 already waiting, rejects unsent with an error carrying
    /// `budget: true` and `retryAfter` (ms). Any 429 Discord answers pauses every plugin's
    /// requests for its `retry_after`, and a captcha or verification answer pauses them for
    /// 30 minutes, so don't retry 429s or budget rejections yourself.
    request(path: string, init?: FetchInit): Promise<FetchResponse>;
    get(path: string, init?: FetchInit): Promise<FetchResponse>;
    delete(path: string, init?: FetchInit): Promise<FetchResponse>;
    post(path: string, body?: string | object, init?: FetchInit): Promise<FetchResponse>;
    put(path: string, body?: string | object, init?: FetchInit): Promise<FetchResponse>;
    patch(path: string, body?: string | object, init?: FetchInit): Promise<FetchResponse>;
  }

  interface LocalOptions {
    /// Shown as the sender, "Phoenix" by default.
    author?: string;
    guildId?: string;
    embeds?: Embed[];
  }

  interface SendAttachment {
    id: string;
    filename: string;
    uploaded_filename?: string;
    description?: string;
    [key: string]: unknown;
  }

  interface SendPayload {
    content?: string;
    attachments?: SendAttachment[];
    [key: string]: unknown;
  }

  /// Messages shown only on this device. Nothing reaches Discord, and they land just before the
  /// next gateway event Phoenix handles.
  interface Messages {
    /// Returns the new message's id.
    addLocal(channelId: string, content: string, options?: LocalOptions): string;
    updateLocal(message: Partial<Message> & { id: string; channel_id: string }): boolean;
    deleteLocal(channelId: string, id: string): boolean;
    /// Runs before a message from the message box is sent, after any slash command. Return a
    /// string to send that instead, `false` to cancel, or nothing to leave it.
    onSend(interceptor: (text: string, ctx: UiContext) => string | false | void): Remover;
    /// Runs when a custom emoji is pressed in the emoji picker under the message box (not the
    /// reaction picker), with its id. Return text to add to the end of the message box instead of
    /// what Phoenix would do (insert it, or show a Nitro ad for a locked one), or nothing to leave
    /// the press to Phoenix. While a handler exists, Phoenix counts emojis that need Nitro as
    /// usable in the message box, so its picker and autocomplete show them without a lock.
    /// Reactions and the rest keep the lock, and nothing else about Nitro changes. Desktop has no
    /// picker presses to report: the handler is never called there, only the unlock applies.
    onEmojiPick(handler: (emojiId: string, ctx: UiContext) => string | void): Remover;
    /// Runs when a sticker is pressed in the picker under the message box, with its id. Return
    /// `true` to take the press, so Phoenix neither sends the sticker nor shows a Nitro ad, or
    /// nothing to leave it to Phoenix. Desktop also runs it for stickers sent from autocomplete,
    /// and while a handler exists, a sticker needing Nitro that no handler takes goes to Discord,
    /// which refuses it.
    onStickerPick(handler: (stickerId: string, ctx: UiContext) => boolean | void): Remover;
  }

  /// `channelId` is the open channel, `reply` posts a local message there.
  interface UiContext {
    channelId: string | null;
    /// The signed-in user's snowflake id, when available from Phoenix's cache.
    currentUserId: string | null;
    reply(text: string): string;
  }

  interface MessageContext extends UiContext {
    messageId: string;
    /// The message as Phoenix cached it, when it did. It carries no send state, so a message
    /// that failed to send (`SEND_FAILED` on the web) cannot be told apart yet.
    message?: Message;
  }

  /// What an `addMenuAction` row's menu was opened on. The id is under `id`
  /// and under the name its own kind carries, so a row registered for one
  /// menu can read either. Unlike `UiContext.channelId`, a channel menu's
  /// `channelId` is the channel that was right clicked, not the open one, and a
  /// `"guild"` row's `guildId` is the server whose icon or header menu it is in.
  interface MenuContext {
    target: "user" | "channel" | "guild";
    id: string;
    userId?: string;
    channelId?: string;
    guildId?: string;
    /// The signed-in user's snowflake id, when available from Phoenix's cache.
    currentUserId: string | null;
  }

  type NodeMatch = string | { exact: string } | { prefix: string };

  /// What `addTextRecolor` returns. `set` replaces the whole table (ID number as a decimal
  /// string to a color); `clear` empties it; `remove` takes the recolor out.
  interface TextRecolor {
    set(colors: Record<string, number | { primary: number; secondary?: number | null }>): void;
    clear(): void;
    remove(): void;
  }

  interface NodeInfo {
    readonly id: number;
    /// Phoenix `ViewKind` when Remote Debug Shell is enabled, else `null`.
    readonly kind: string | null;
    readonly accessibilityId: string | null;
    readonly parent: number | null;
    readonly children: number[];
    readonly sheet: number | null;
    readonly list: number | null;
    readonly on: string[];
  }

  interface MountNode {
    /// Phoenix `ViewKind` (e.g. `"view"`, `"text"`, `"image"`, `"banner"`, `"sheet"`).
    kind?: string;
    /// Phoenix props (`padding`/`margin` accept `[left, top, right, bottom]` or a number).
    props?: Record<string, unknown>;
    children?: MountNode[];
    /// Tap handler (`on: ["press"]` is added automatically).
    onPress?(): void;
    /// Dismiss handler (for overlays like `"sheet"`).
    onDismiss?(): void;
  }

  interface MountOptions {
    before?: "start" | "end" | number;
  }

  interface ViewEvent {
    readonly node: number;
    readonly event: string;
    readonly payload: unknown;
    readonly accessibilityId: string | null;
    /// Resolved when the event carries a row `index` pointing at a message row.
    readonly messageId?: string;
    readonly channelId?: string | null;
    readonly currentUserId?: string | null;
    readonly message?: Message;
    /// Desktop, on `rowDoubleTap`: presses the row's message menu item `action`, like
    /// `"message.actions.reply"`, without showing the menu.
    readonly press?: (action: string) => void;
  }

  interface PropPatchOptions {
    /// `"node"` (default) patches the matching node, `"sheet"` patches its enclosing sheet and
    /// wrapper, `"list"` patches its enclosing virtualized list.
    target?: "node" | "sheet" | "list";
    /// Remove this rule automatically after its first match.
    once?: boolean;
    /// Auto-expire this rule after `timeoutMs` milliseconds.
    timeoutMs?: number;
  }

  interface ProfileContext extends UiContext {
    /// Null for profiles with a default avatar.
    userId?: string;
    /// The server the profile was opened in, where known (Desktop `addProfileSection`).
    guildId?: string;
  }

  /// An SVG icon: its shape is filled with `color` (32-bit ARGB), whatever fills the source has.
  /// Android and iOS draw no SVG and show the image at `uri` (PNG, WebP or a `data:` URI) as it is,
  /// so it carries its own color there. Desktop Phoenix shows a `uri` image in place of the SVG in
  /// channel decorations and server tooltips, and keeps the SVG where the image cannot be drawn
  /// there and everywhere else. `frames` (up to 60) animates it in place of `svg`, each shown
  /// for `frameMs` (default 100) in a loop: Desktop Phoenix plays them in channel decorations and
  /// shows whichever frame is due when it draws one elsewhere.
  /// `radius` rounds a `uri` image's corners, in pixels (Desktop Phoenix only); half the icon's size
  /// or more draws it round.
  type RenderedIcon = { color?: number; uri?: string; radius?: number } & (
    | { svg: string }
    | { frames: string[]; frameMs?: number }
  );

  /// Text a `render` returns: plain, colored (32-bit ARGB), or nothing. Under a message's content,
  /// `tint` also colors the message's author and text (32-bit ARGB); `text` may then be empty.
  /// `textColor` (32-bit ARGB) mixes into the message's body text color alone, its alpha the
  /// share, on Desktop Phoenix; `tint` wins over it.
  /// `icons` are drawn in place of `text` where the client can draw them (member and header
  /// decorations), and `text` shows everywhere else. With `markup`, a message accessory's `text`
  /// is Discord markup (mentions, emojis, `<t:...>` timestamps and markdown) drawn like a message
  /// in its server and channel, `color` the text markdown leaves alone; Desktop Phoenix draws it,
  /// and runtimes without it show the text as it is.
  type Rendered =
    | string
    | {
        text?: string;
        color?: number;
        tint?: number;
        textColor?: number;
        /// How `textColor` mixes: `"srgb"` (the default) or `"oklab"`, as CSS
        /// `color-mix(in oklab, textColor share%, text)`. Desktop Phoenix only.
        textColorMix?: "srgb" | "oklab";
        icons?: RenderedIcon[];
        markup?: boolean;
        /// Under a message's content, on Desktop Phoenix: a wash (32-bit ARGB, its alpha how
        /// strong) behind the whole message row, avatar and header included.
        background?: number;
        /// Under a message's content, on Desktop Phoenix: draws this `text` inside the message,
        /// after its header and before its content, instead of under it, one line per line of
        /// `text`. There it is plain text in `color`: `markup` shows as phones show it (mentions
        /// as names, custom emojis as `:name:`, timestamps as local dates and times, no markdown
        /// markers). Builds where the body cannot be reached draw it over the row instead, or
        /// first under the content of a row with a header.
        above?: boolean;
        /// Under a message's content, on Desktop Phoenix: folds the message's row into this one
        /// line until it is pressed, which shows the row. `collapseOpen` is the line drawn over the
        /// open row, which a press folds again (an open row has none without it).
        collapse?: string;
        collapseOpen?: string;
      }
    | null
    | undefined
    | false;

  /// One item `addProfileBadgeDecoration` draws: `Rendered` with a `tooltip` (at most 120
  /// characters) shown above it on hover.
  type ProfileBadgeDecoration = Rendered | ({ tooltip?: string } & Exclude<Rendered, string | null | undefined | false>);

  /// Undoes a registration. `update` draws it again, asking the plugin anew; for a message
  /// accessory, `update(messageId)` redraws only that message, and for a profile tab or a member
  /// decoration, `update(userId)` only that user's.
  interface Remover {
    (): void;
    update?(id?: string): void;
  }

  /// A pressable piece of text, or plain text without `onPress`. `color` (32-bit ARGB) wins over
  /// `danger`.
  interface ProfileAction {
    label: string;
    danger?: boolean;
    color?: number;
    onPress?(): void;
  }

  /// What a profile tab shows, top to bottom. Colors follow the profile's theme.
  type ProfileBlock =
    /// A paragraph, with an optional heading above it.
    | { type: "text"; text: string; title?: string; color?: number }
    /// A post by someone, laid out like a chat message: avatar (an image URL), then the name,
    /// `badges` (image URLs) and a muted `subtitle` like a date, the text (custom emoji such as
    /// `<:name:id>` show as images), `images` under it, and a row of actions. `onLongPress` runs
    /// when the entry is held.
    | {
        type: "entry";
        avatar?: string;
        title: string;
        subtitle?: string;
        text: string;
        badges?: string[];
        images?: string[];
        actions?: ProfileAction[];
        /// A column at the entry's end, like ▲ score ▼ votes.
        side?: ProfileAction[];
        onLongPress?(): void;
      }
    /// A text box. `onSubmit` gets its text when the keyboard's send key is pressed, and the box
    /// empties. What is typed survives the page being drawn again.
    | {
        type: "input";
        placeholder?: string;
        onSubmit(text: string): void;
        /// A send button at the box's end, which submits like the send key.
        sendButton?: boolean;
      }
    | { type: "button"; label: string; danger?: boolean; onPress(): void }
    /// Buttons side by side.
    | { type: "buttons"; buttons: ProfileAction[] };

  /// A node of an `openView` tree. Colors are 32-bit ARGB (the alpha is ignored). Per type:
  /// `row` (`gap`, `align`, default `"center"`, `wrap`), `column` (`gap`, `align`, default
  /// `"stretch"`), `text` (`text`, `style`, `color`), `button` (`label`, `style`, `active`,
  /// `disabled`, `onPress`), `image` (`url`, `width`, `height` in px; one the plugin may not draw
  /// is left out), `scroll` (`maxHeight` px), `slider` (`min`, `max`, `step`, `value`;
  /// `onChange(number)` on each step of a drag), `divider`, `select` (`options`, `value`;
  /// `onChange(value)`), `toggle` (`label`, `value`; `onChange(boolean)`), `input` (`text`,
  /// `placeholder`, `multiline`; `onChange(text)`), `badge` (`text`, `color`), and `box`: its
  /// children in a row on `background`, pressable with `onPress`, and `onContextMenu` on a right
  /// click (`ui.popupMenu` from there opens at it). At most 4000 nodes.
  interface ViewNode {
    type:
      | "row"
      | "column"
      | "text"
      | "button"
      | "image"
      | "scroll"
      | "slider"
      | "divider"
      | "select"
      | "toggle"
      | "input"
      | "badge"
      | "box";
    children?: ViewNode[];
    text?: string;
    label?: string;
    style?: "body" | "muted" | "heading" | "label" | "code" | "primary" | "secondary" | "danger" | "ghost";
    color?: number;
    background?: number;
    gap?: "none" | "xs" | "sm" | "md" | "lg" | "xl";
    align?: "start" | "center" | "end" | "stretch";
    wrap?: boolean;
    url?: string;
    width?: number;
    height?: number;
    maxHeight?: number;
    min?: number;
    max?: number;
    step?: number;
    value?: number | string | boolean;
    options?: { value: string; label?: string }[];
    placeholder?: string;
    multiline?: boolean;
    active?: boolean;
    disabled?: boolean;
    onPress?(): void;
    onChange?(value: number | string | boolean): void;
    onContextMenu?(): void;
  }

  /// A run of panel text. With `onPress` or `onContextMenu` it is pressable; `ui.popupMenu`
  /// called from `onContextMenu` opens at the right click.
  interface PanelText {
    text: string;
    onPress?(): void;
    onContextMenu?(): void;
  }

  interface UserPanel {
    /// A URL drawn as a small square before the title and subtitle, like a song's cover art.
    /// A web image needs `http`, and one the plugin may not draw is left out.
    image?: string;
    /// Draws `image` large above the text instead of small beside it.
    imageExpanded?: boolean;
    /// Runs when the image is clicked, and on a right click.
    onImagePress?(): void;
    onImageContextMenu?(): void;
    /// An image URL drawn dimmed behind the whole panel, like the album's art.
    background?: string;
    /// Shows `buttons` only while the pointer is over their row, which keeps its room.
    /// Builds without native hover styles show them always.
    hoverControls?: boolean;
    /// One line each unless broken with `\n` (plain strings only); text past the panel's width
    /// is cut, so wrap long text yourself. Pieces make parts of the line pressable.
    title: string | PanelText[];
    /// Left out (or empty), the title stands alone and the card is a line shorter.
    subtitle?: string | PanelText[];
    /// More lines under the subtitle, in its muted color.
    lines?: (string | PanelText[])[];
    /// A bar filled to `value` (0 to 1) in the theme's accent color, with `start` and `end`
    /// under its ends, like a song's elapsed and total time. With `onSeek` it is Discord's
    /// slider, and `onSeek` runs with the fraction (0 to 1) it is dragged to, on each step of a
    /// drag; for about 1.5 s after a drag the slider ignores `value`, so debounce and update.
    progress?: { value: number; start?: string; end?: string; onSeek?(fraction: number): void };
    /// A horizontal volume slider in its own row above the buttons (Discord's slider; left out
    /// on builds without it). `value` is 0 to 1; `onChange` runs with the fraction on each drag step.
    volume?: { value: number; onChange(fraction: number): void };
    /// Looks of the panel; unknown keys are ignored. Colors are `#rrggbb`, `#rrggbbaa` or a theme
    /// token: `text`, `strong`, `muted`, `accent`, `border`, `icon`, `surface`.
    style?: UserPanelStyle;
    buttons?: UserPanelButton[];
  }

  interface UserPanelStyle {
    titleColor?: string;
    subtitleColor?: string;
    /// 100 to 900, or `normal`, `medium`, `semibold`, `bold`. Default `semibold`.
    titleWeight?: number | "normal" | "medium" | "semibold" | "bold";
    /// Px, 9 to 18 (default 14 and 12); each line is 6 px taller than its font.
    titleSize?: number;
    subtitleSize?: number;
    /// Px, 0 to 24 (default 8), and the corner radius, 0 to 32 (default 8).
    padding?: number;
    radius?: number;
    /// Side of the image beside the text, px 16 to 96 (default: the title and subtitle's height,
    /// 38); the heading row is as tall as the image or the text, whichever is taller.
    imageSize?: number;
    /// The buttons' icon size, px 10 to 24 (default 1.25rem); the row is 8 px taller.
    iconSize?: number;
    /// Room between the card's parts, px 0 to 12 (default 6).
    gap?: number;
    /// The card's own background, and the one behind a hovered button.
    background?: string;
    hoverBackground?: string;
    /// The plain progress bar's fill and the active buttons' color.
    accent?: string;
  }

  interface UserPanelButton {
    label: string;
    /// SVG source, drawn in Discord's icon color in place of `label`.
    icon?: string;
    /// Draws the icon in the theme's accent color, like a toggle that is on.
    active?: boolean;
    /// Small text in the accent color after the icon, like repeat-one's "1".
    badge?: string;
    onPress?(): void;
    /// Runs on a right click, which then does not run `onPress`. `ui.popupMenu` called from here
    /// opens at the clicked spot.
    onContextMenu?(): void;
  }

  interface UserPanelHandle {
    (): void;
    update(panel: UserPanel | null): void;
  }

  /// A drawable in Phoenix's resources, like `res://ic_mana_puzzle_piece_plus`.
  type Icon = string;

  interface ButtonOptions {
    icon: Icon;
    label: string;
    /// Optional 32-bit ARGB icon tint.
    tint?: number;
    priority?: number;
    onPress(ctx: UiContext): void;
    /// Desktop, for `addComposerButton` and `addAccountButton`: runs on a right click, which then
    /// does not run `onPress`. Without it a right click does nothing. `ui.popupMenu` called from
    /// here opens at the clicked spot.
    onContextMenu?(ctx: UiContext): void;
  }

  interface ButtonPatch {
    icon?: Icon;
    label?: string;
    /// 32-bit ARGB icon tint; pass `null` to reset to the default color.
    tint?: number | null;
  }

  interface ButtonRemover {
    (): void;
    update(patch: ButtonPatch): void;
  }

  /// What `addFilePreviewButton` returns.
  interface FilePreviewButtonRemover extends ButtonRemover {
    /// Another label or icon on one preview's button only: attachment preview `index` of message
    /// `messageId`. No patch, or an empty one, gives it the button's own back.
    setFor(messageId: string, index: number, patch?: { label?: string; icon?: string }): void;
  }

  /// What a file preview button's `onPress` hands over.
  interface FilePreviewPress {
    messageId: string;
    /// Which of the message's text previews, from 0, in the order Discord draws them.
    attachmentIndex: number;
  }

  /// What `onComposerChange` hands over.
  interface ComposerState {
    channelId: string;
    /// The message box's text.
    text: string;
    /// The selection's ends in UTF-16 units like `text`'s indexes, start first. Equal when nothing
    /// is selected, and both 0 on builds where the selection is not found.
    selectionStart: number;
    selectionEnd: number;
    /// Whether the message box has the keyboard focus.
    focused: boolean;
  }

  /// One run of a composer label's text.
  interface ComposerLabelPart {
    text: string;
    /// 32-bit ARGB, Discord's muted text by default.
    color?: number;
  }

  interface ComposerLabelOptions {
    parts: ComposerLabelPart[];
  }

  interface ComposerLabelRemover {
    (): void;
    update(patch: ComposerLabelOptions): void;
  }

  interface PageButton {
    label: string;
    /// A `res://` drawable URI, or a message action accessibility id to borrow its icon.
    icon?: Icon;
    danger?: boolean;
    onPress(): void;
  }

  type PageSection =
    | { type: "code"; title?: string; text: string; monospace?: boolean; highlight?: boolean }
    | { type: "text"; title?: string; text: string }
    | { type: "buttons"; title?: string; buttons: PageButton[] };

  interface PageHandle {
    close(): void;
  }

  interface NotifyOptions {
    title: string;
    body?: string;
    /// A `res://` drawable URI (defaults to `res://ic_mana_puzzle_piece_plus`). Not drawn on
    /// desktop.
    icon?: Icon;
    /// 32-bit ARGB color for the leading icon badge, a dot on desktop (defaults to Discord
    /// Blurple).
    accent?: number;
    /// Auto-dismiss after this many milliseconds (defaults to 5000; pass 0 to stay until dismissed).
    durationMs?: number;
    /// Runs when the notification banner is tapped, or on desktop when its Open button is pressed.
    onPress?(): void;
    /// An `https` picture on the banner's left, like an avatar or a server icon, from a host the
    /// plugin may load images from (Discord's CDN, or any with `http`). Desktop only.
    image?: string;
    /// The picture's shape, `"circle"` by default; `"square"` rounds its corners.
    imageShape?: "circle" | "square";
  }

  /// Plugin UI next to Phoenix's own. Plugin callbacks run off the UI threads, so drawn results
  /// land a moment after the screen they belong to. Everything goes away when the plugin is
  /// turned off.
  interface Ui {
    /// In the chat header, left of search. On Desktop Phoenix, in the channel toolbar after the
    /// member list button (where Discord shows one), with `label` as its tooltip and `icon` mapped
    /// to Mana's icon of that name (`res://ic_mana_panel_open` is `PanelOpen`); `tint` is ignored.
    addHeaderButton(options: ButtonOptions): ButtonRemover;
    /// In the message box, left of the emoji button. On Desktop Phoenix too when `icon` is SVG
    /// source, drawn in the bar's icon color, or in `tint` while it is set; a `res://` icon shows
    /// `label` instead.
    addComposerButton(options: ButtonOptions): ButtonRemover;
    /// Desktop only, absent where the build's message box can not be read: runs `handler` whenever
    /// the message box of the channel being shown changes what it holds, which is its text, its
    /// selection, its focus or the channel. It also runs once after registering with the box as it
    /// is, when it has been read. Handlers run off the draw, so a change is seen a frame late. The
    /// handler is only given the active window's box. Returns a function that stops it.
    onComposerChange?(handler: (state: ComposerState) => void): () => void;
    /// Desktop only, absent where the message box is not hooked: draws small text in the
    /// message box's bottom right corner (12px, 4px up and 11px in), over the box and out of its
    /// layout. A label with no text is not drawn.
    addComposerLabel?(options: ComposerLabelOptions): ComposerLabelRemover;
    /// In the account row at the foot of the channel list, left of Mute, drawn like its buttons:
    /// `icon` as SVG source in the row's icon color, or in `tint` while it is set, with `label` as
    /// its tooltip. A `res://` icon shows `label` instead. Only Desktop Phoenix draws it;
    /// elsewhere it does nothing.
    addAccountButton(options: ButtonOptions): ButtonRemover;
    /// In the inbox's header, left of its friend requests and mark all read buttons, drawn like
    /// `addAccountButton`'s with `label` as its tooltip. Desktop Phoenix only; absent on older
    /// runtimes, and on builds where element ids aren't hooked it logs a warning and does nothing.
    addInboxButton?(options: ButtonOptions): ButtonRemover;
    /// A button in the row under each text file preview of a message (next to Discord's expand and
    /// download buttons), drawn like `addAccountButton`'s with `label` as its tooltip. Desktop
    /// Phoenix only. On builds where element ids aren't hooked it logs a warning and does
    /// nothing.
    addFilePreviewButton(options: {
      label: string;
      icon?: string;
      tint?: number;
      onPress(press: FilePreviewPress): void;
    }): FilePreviewButtonRemover;
    /// A line under each message's content, or after its timestamp with `placement: "header"`.
    /// It runs once per message and place, and the result is kept until `update`.
    addMessageAccessory(options: {
      placement?: "content" | "header";
      priority?: number;
      render(ctx: MessageContext): Rendered | Promise<Rendered>;
    }): Remover;
    /// Text or icons after a user's name in the member list and on their DM in the DM list.
    /// Absent on runtimes from before it. It runs once per user, and the result is kept until
    /// `update(userId)`.
    addMemberDecoration?(options: {
      priority?: number;
      /// `"start"` (the default) draws after the name's box, which member rows with an activity
      /// or status line push toward the row's right end. `"inline"` is meant for right after the
      /// name inside that box; it currently draws like `"start"` everywhere (drawing inside the
      /// name broke member rows), so plugins may keep asking for it.
      side?: "start" | "inline";
      render(ctx: { userId: string }): Rendered;
    }): Remover;
    /// Text or icons before a channel's name in the channel list, drawn on Desktop Phoenix on
    /// Windows and doing nothing elsewhere. It runs once per channel, and the result is kept
    /// until `update(channelId)`.
    addChannelDecoration?(options: {
      priority?: number;
      /// `"start"` (the default) draws before the name, `"leading"` at the row's left edge before
      /// the channel's type icon, and `"end"` at the row's right end. Builds where the type icon's
      /// slot is not found draw `"leading"` like `"start"`.
      side?: "start" | "leading" | "end";
      render(ctx: { channelId: string }): Rendered;
    }): Remover;
    /// Icons right after the author's name in message headers. Absent on runtimes from before it.
    /// Only `icons` are drawn, except on Desktop Phoenix for Windows and x86-64 Linux, which draw
    /// `text` in `color` for a result without icons. Like `addMemberDecoration`, it runs once per
    /// author and the result is kept until `update(userId)`.
    addMessageHeaderDecoration?(options: {
      priority?: number;
      /// `"start"` (the default) draws right after the author's name, before its server tag and
      /// badges; `"end"` after the header
      /// row's last piece: the timestamp in cozy mode, the name's tags and badges in compact mode,
      /// where the timestamp comes before the name. Desktop Phoenix on Windows and x86-64 Linux
      /// only; elsewhere, and on builds where the row's end is not found, `"end"` draws like
      /// `"start"`.
      side?: "start" | "end";
      render(ctx: { userId: string }): Rendered;
    }): Remover;
    /// Icons on a user's profile (the popout and the full profile), right of Discord's badge box on
    /// its line, outside it, each with its `tooltip`. `render` returns one item or a list: drawn
    /// like a member decoration's (its `icons`, else its `text`), at most 16 per user across
    /// plugins. It runs once per user, off Discord's UI thread (no promises), and what it returns
    /// is kept until `update()` (every user) or `update(userId)`; return nothing to draw nothing.
    /// The row takes no room in the profile, so a badge box at the card's right edge can push it
    /// out of view. Desktop Phoenix only, and absent where the element layout hook is not found,
    /// where `setProfileBadges` is the fallback.
    addProfileBadgeDecoration?(options: {
      priority?: number;
      /// Accepted for compatibility: `"badges"` and `"name"` both draw at the end of the badge
      /// row (popout, DM side profile, full profile), in its flow, sized like the badges.
      /// Runtimes from before it ignore it.
      fullProfile?: "badges" | "name";
      render(ctx: { userId: string }): ProfileBadgeDecoration | ProfileBadgeDecoration[];
    }): Remover;
    /// Recolors text Discord paints under an element whose ID matches `match` (a string is an
    /// exact ID), by the number that ends that ID (`id: "suffix"`, the only kind): `set` takes
    /// that number (a user id for `user-mention:<id>`, `reactor-…-<id>`, `voter-<id>`) to a
    /// 32-bit ARGB color, the text keeping its own alpha. `inner` picks the text: `"own"` (the
    /// default) only text with no named ID between it and the match, `"any"` everything under
    /// it, or a `NodeMatch` the deepest named ID over the text must match. `{ primary,
    /// secondary }` draws `primary` alone for now (no gradient yet). Icons, emoji and images
    /// keep their colors. The ID names are Discord's and may change in a build; DevTools
    /// Elements shows them. Desktop Phoenix only; where the element hooks were not found the
    /// handle does nothing. Costs nothing while no table has a color.
    addTextRecolor?(options: {
      match: NodeMatch;
      id?: "suffix";
      inner?: "own" | "any" | NodeMatch;
    }): TextRecolor;
    /// Gives `userId` these badges on their profile (the popout and the full profile), after
    /// Discord's own and FourCord's, replacing what this plugin set for them before; `null`
    /// or an empty list takes them away. Like Vencord's badge API, `description` is the tooltip.
    /// A badge's picture is an `https` address (from a host the plugin may load images from, as
    /// `notify`'s `image`) or SVG painted by the runtime: `svg` is a `viewBox` and `<path d>`
    /// shapes, filled with `color` (32-bit ARGB, white by default), so a plugin can colour an
    /// icon by status. At most 8 badges per user and 20000 users per plugin. The profile is
    /// fetched when it opens, so badges apply from the next time one does. Desktop only,
    /// absent on runtimes from before it and where the media fetch could not be hooked. They go
    /// away with the plugin.
    setProfileBadges?(
      userId: string,
      badges:
        | {
            /// `[a-z0-9_-]`, up to 48 characters.
            id: string;
            /// The tooltip, at most 120 characters.
            description: string;
            icon: string | { svg: string; color?: number } | { uri: string };
            /// An `https` address the badge opens when clicked.
            link?: string;
          }[]
        | null,
    ): void;
    /// Discord's notice bar: a strip across the top of the window with `message`, an optional
    /// button and a close cross, kept until it is closed. Like Discord's, they come one at a
    /// time and the next waits. `color` is `"warning"` (the default), `"brand"`, `"info"`,
    /// `"positive"` or `"danger"`. The button shows `buttonText` (or "OK" with `onPress`) and
    /// closes the bar as it runs `onPress`; `onClose` runs when the cross closes it. Returns a
    /// function that takes it away. Desktop only, and absent on runtimes from before it and where
    /// the overlay could not be hooked.
    showNotice?(options: {
      message: string;
      color?: "warning" | "brand" | "info" | "positive" | "danger";
      buttonText?: string;
      onPress?(): void;
      onClose?(): void;
    }): () => void;
    /// A row at the bottom of a server's tooltip in the server list, each piece side by side:
    /// colored text, a little larger and bolder than the tooltip's own, or icons. Desktop only,
    /// and absent on runtimes from before it. It runs once per server, off Discord's UI thread,
    /// and what it returns is kept until `update(guildId)`. Return nothing to add no row.
    addServerTooltip?(options: {
      priority?: number;
      render(ctx: { guildId: string }): Rendered | Rendered[];
    }): Remover & {
      /// Whether this server's tooltip is the latest one opened. Checked after a delay, it tells a
      /// server the pointer stopped on from one it swept past (not from one it then left).
      isLatest?(guildId: string): boolean;
    };
    /// A button under Home in the server list, labeled `label`. Desktop only, absent on runtimes
    /// from before it, and a no-op where the server list could not be hooked. `update` changes the
    /// label (only `label` is read).
    addServerListButton?(options: { label: string; onPress(): void }): ButtonRemover;
    /// A row in the message long-press menu, above Delete. The menu closes on press.
    addMessageAction(options: {
      label: string;
      icon?: Icon;
      danger?: boolean;
      priority?: number;
      visible?(ctx: MessageContext): boolean | Promise<boolean>;
      /// Required unless `children` is given.
      onPress?(ctx: MessageContext): void;
      /// Makes the row a submenu of these. Desktop shows a native submenu, or the rows inline on a
      /// build without one to copy; phones ignore it for now and need `onPress`.
      children?: { label: string; icon?: Icon; danger?: boolean; onPress(ctx: MessageContext): void }[];
    }): Remover;
    /// A row in the context menu on a person (the member list, a message's
    /// author, a voice channel, a DM), on a channel in the channel list, or on
    /// a server in the server list, under Discord's own rows. The menu closes
    /// on press. Desktop only. `"guild"` rows show in the server icon's
    /// right-click menu and, on Windows builds where it could be hooked, at the
    /// end of the dropdown under the server name above the channel list; both
    /// show them without icons, a row's `children` listed flat in its place.
    addMenuAction?(options: {
      target: "user" | "channel" | "guild";
      label: string;
      icon?: Icon;
      danger?: boolean;
      priority?: number;
      /// Asked once each time the menu opens, and never awaited: a promise
      /// counts as shown.
      visible?(ctx: MenuContext): boolean | Promise<boolean>;
      /// Required unless `children` is given.
      onPress?(ctx: MenuContext): void;
      /// Makes the row a submenu of these.
      children?: { label: string; icon?: Icon; danger?: boolean; onPress(ctx: MenuContext): void }[];
      /// Asked as the submenu opens, so a row can say what pressing it will do
      /// for what the menu is on ("Unfavorite" rather than "Favorite"). Return
      /// one entry per `children` row; anything else leaves them as registered.
      relabel?(ctx: MenuContext): (string | { label: string; icon?: Icon; danger?: boolean })[];
    }): Remover;
    /// A section at the end of a profile's main tab.
    /// Desktop: drawn under the role list of a server member's profile (the popout and the full
    /// profile), so it shows only in servers: `title` (with an `action` button by it), then each
    /// item `render` returns as a chip in its `color`, wrapping. `ctx` names the user and, where
    /// Discord fetched the profile for a server, `guildId`. What `render` returns is kept per user
    /// and server until `update()` (every profile) or `update(userId)`; returning nothing or an
    /// empty array draws no section. Desktop draws it like Discord's role list: a 12 px title row,
    /// and each chip a dot in the item's `color` before its text.
    addProfileSection(options: {
      title: string;
      priority?: number;
      render(ctx: ProfileContext): Rendered | Rendered[] | Promise<Rendered | Rendered[]>;
      /// Desktop: a small text button at the end of the title row; `onPress` gets the profile
      /// open then.
      action?: { label: string; onPress(ctx: ProfileContext): void };
      /// Desktop: the title gets a chevron and a press on it folds the chips away (the title then
      /// shows their count) or unfolds them. The fold is kept for the section, on every profile,
      /// until the plugin unloads.
      collapsible?: boolean;
      /// Starts a `collapsible` section folded (default false), e.g. from `phoenix.storage`.
      collapsed?: boolean;
      /// Called after each press on a `collapsible` title, `true` when it folded, so the plugin
      /// can remember it.
      onToggle?(collapsed: boolean): void;
    }): Remover;
    /// A tab of its own on profiles, after Phoenix's tabs. `render` runs when the profile opens
    /// (not when the tab is picked), and its page stays until `update`.
    /// Desktop: the tab sits in the full profile's tab list, ahead of Phoenix's tabs, and opens
    /// its page over the profile when pressed (`render` runs then). Builds without that hook
    /// put it in the message menu instead, for the message's author.
    /// `update()` or `update(userId)` redraws the open page; `update({ title })` renames the tab.
    addProfileTab(options: {
      title: string;
      priority?: number;
      render(ctx: ProfileContext): ProfileBlock[] | Promise<ProfileBlock[]>;
    }): Remover & { update(arg?: string | { title?: string }): void };
    /// Without `message`: a bottom sheet of `options` like Discord's message menu (a plain list
    /// dialog until that menu has been opened once). An option's `icon` is a drawable, or the
    /// accessibility id of a message menu row to borrow its icon, like `"message.actions.delete"`.
    /// With `message`: a dialog with the text and up to three buttons (`options[0]` is the main
    /// one). Resolves to the index picked, or -1 when it was dismissed.
    /// Desktop: a small menu like Discord's context menus at the spot a plugin button was just
    /// right clicked (from its `onContextMenu`), above it. A row with `checked` ends in a
    /// checkbox. Without a recent right click, a `choose` dialog of the same rows. Resolves to
    /// the index picked, or -1 when the menu closed otherwise.
    popupMenu?(options: {
      title?: string;
      items: { label: string; checked?: boolean; danger?: boolean }[];
    }): Promise<number>;
    choose(options: {
      title?: string;
      message?: string;
      options?: (string | { label: string; icon?: Icon; danger?: boolean })[];
    }): Promise<number>;
    /// A native page with a tab bar and the chosen tab's text under it, like Vencord's edit
    /// history modal. `selected` is a tab's index (the last by default), `notice` a note under the
    /// bar for every tab, and a `disabled` tab is drawn but cannot be chosen. Desktop only.
    showTabs?(options: {
      title?: string;
      tabs: { label: string; text: string; disabled?: boolean }[];
      selected?: number;
      notice?: string;
    }): { close(): void; select(index: number): boolean };
    /// A native dialog drawing `root`, like a wasm plugin's page: rows and columns of text,
    /// buttons, images, sliders, selects, toggles, inputs, badges and boxes. A `subtitle`, `size`
    /// or `footer` (its buttons replace Close) makes it a dialog. `update` draws a new tree in
    /// place, `close` takes it away without `onClose`, which runs when the user closes it.
    /// `title`, `subtitle`, `size` and `footer` are read once, at open; `update` keeps them.
    /// One dialog shows at a time: opening another closes this one and runs its `onClose`. Desktop only; absent on runtimes from before it, and it
    /// throws where this build's dialogs were not found.
    openView?(options: {
      title: string;
      subtitle?: string;
      size?: "small" | "medium" | "large";
      root: ViewNode;
      footer?: ViewNode;
      onClose?(): void;
    }): { update(root: ViewNode): void; close(): void };
    /// Shows a scrollable text/code viewer sheet (with optional syntax highlighting and action
    /// rows such as Copy). Resolves to the chosen option index, or -1 when dismissed.
    showSheet(options: {
      title?: string;
      text: string;
      monospace?: boolean;
      highlight?: boolean;
      options?: (string | { label: string; icon?: Icon; danger?: boolean })[];
    }): Promise<number>;
    /// Pushes a full-screen native Phoenix page onto the active navigator with a header,
    /// working Back button/gesture, scrollable syntax-highlighted code sections, and action buttons.
    openPage(options: { title: string; sections: PageSection[] }): PageHandle;
    /// Hides every Phoenix view matching `accessibilityId` (e.g. `"composer.gift"` or
    /// `"Record Voice Message"`) by omitting it from its parent's child list. Call the returned
    /// function to restore it. Desktop only knows `"composer.gift"`, `"dm.call"` (which there
    /// takes the DM header's video call button with it), and the DM list's `"dm.nitro"`,
    /// `"dm.shop"` and `"dm.quests"` rows.
    hide(accessibilityId: string): Remover;
    /// Hides the count of pending friend requests (the DM list's Friends row, the inbox's Friends
    /// tab, the Friends page's Pending tab and their share of the Home button's count) or message
    /// requests (the DM list's Message Requests row and their share of the Home button's count)
    /// until the returned function runs. The requests themselves stay listed. Desktop only.
    hideCount?(count: "friendRequests" | "messageRequests"): Remover;
    /// Turns off Desktop Phoenix's solo DM call disconnect after 3 minutes (`"dmCall"`) or the
    /// guild AFK move and disconnect (`"guildAfk"`) until the returned function runs. Desktop
    /// only.
    disableCallIdle?(timer: "dmCall" | "guildAfk"): Remover;
    /// Skips one of Discord's link checks until the returned function runs: `"domain"` trusts
    /// every web link's domain, so no "Leaving Discord" dialog asks first (protocol links and
    /// blocked domains keep their checks), and `"file"` stops the "Potentially Dangerous
    /// Download" warning for links to files that can run code. Desktop only.
    alwaysTrust?(kind: "domain" | "file"): Remover;
    /// Works around a Discord bug where, during a call, switching to the minimized window from the
    /// taskbar or Alt+Tab makes it foreground but leaves it minimized: the main window is restored
    /// when that happens, and the Windows "ding" COM plays for input it discards while the voice
    /// engine waits on a call (mic on) is silenced, until the returned function runs. Desktop
    /// Windows only; absent elsewhere.
    fixTaskbarRestore?(): Remover;
    /// Lets avatars opened in the media viewer be copied and saved, with the viewer's menu and
    /// buttons, the way attachments are, until the returned function runs. It applies to the
    /// avatars opened from then on. Desktop only, absent on runtimes from before it, and a no-op
    /// where the viewer could not be hooked.
    unlockAvatarViewer?(): Remover;
    /// Unlocks Go Live's Nitro and boost tiers (HD, 1080p, 1440p, Source, 60 FPS) until the
    /// returned function runs. A no-op on mobile and where the checks could not be hooked.
    unlockStreamQuality?(): Remover;
    /// Loads the attachment images Discord fetches from its media proxy at a larger size than
    /// the chat draws them at, up to 2000 by 1200 pixels, until the returned function runs. With
    /// `original: true` they come from the CDN as uploaded. Only attachment images are touched.
    /// Desktop only, absent on runtimes from before it, and a no-op where the media fetch could
    /// not be hooked.
    fixImageQuality?(options?: { original?: boolean }): Remover;
    /// Keeps the profile popout's role list drawn whole, with no "show more" toggle under it,
    /// until the returned function runs. Desktop Phoenix only, and absent where the role list
    /// builder was not found in this build.
    expandProfileRoles?(): Remover;
    /// Collapses the channel sidebar to the server rail until the returned function runs, the
    /// way Discord's member list toggle hides members. The width the user dragged it to comes
    /// back on restore. Available on Desktop Phoenix builds with a recognized sidebar.
    collapseChannels?(): Remover;
    /// Keeps the current channel open after forwarding a message to one channel or user, the
    /// way forwarding to several does, until the returned function runs. Discord shows its
    /// "Message forwarded!" toast instead. Available on Desktop Phoenix builds with a
    /// recognized forward dialog.
    stayAfterForward?(): Remover;
    /// Runs `run` and consumes the key while Discord is focused. `ctrl` or `alt` is required.
    /// Desktop supports letters and digits. Where the GPUI shortcut hook is available, use
    /// Discord's key names such as `up`, `f9` and `escape`. On macOS `ctrl` is Command and `alt`
    /// is Option.
    addShortcut?(options: {
      key: string;
      ctrl?: boolean;
      shift?: boolean;
      alt?: boolean;
      run(): void;
    }): Remover;
    /// Observes or intercepts any Phoenix view event (e.g. `"rowDoubleTap"`, `"press"`),
    /// filtered by event name in Rust. With `intercept: true`, return `false` to pass the event
    /// back to Phoenix; any other return consumes it.
    onEvent(
      event: string,
      handler: (ev: ViewEvent) => boolean | void,
      options?: { intercept?: boolean }
    ): Remover;
    /// Injects a raw view event to Phoenix's Rust guest (e.g. `"press"`, `"dismiss"`,
    /// `"rowLongPress"`).
    dispatch(node: number, event: string, payload?: Record<string, unknown>): boolean;
    /// Runs when a Phoenix node whose `accessibilityId` matches `match` is created.
    onNode(match: NodeMatch, handler: (node: NodeInfo) => void): Remover;
    /// Declaratively patches props synchronously inside Rust's UI batch rewriter (zero JS
    /// overhead per frame). Use `addOn` to append event names to `on` without clobbering Phoenix's
    /// existing listeners.
    patchProps(
      match: NodeMatch,
      patch: { addOn?: string[]; [prop: string]: unknown },
      options?: PropPatchOptions
    ): Remover;
    /// Sends a raw `Op::Update` with Phoenix props to `node`.
    update(node: number, props: Record<string, unknown>): void;
    /// Lists all live Phoenix node ids matching `match`.
    find(match: NodeMatch): number[];
    /// Finds the first live node at or under `root` matching `match`.
    findDown(root: number, match: NodeMatch, maxDepth?: number): number | null;
    /// Reads live tree metadata for `id` from Phoenix's mirrored view tree.
    node(id: number): NodeInfo | null;
    /// The live root Phoenix node id (`Op::Root`), or `null` if not yet seen.
    root(): number | null;
    /// Mounts a raw Phoenix UI subtree onto `parentId` (or `"root"` for the root view). Returns a
    /// function that unmounts and deletes all created nodes.
    mount(parentId: number | "root", node: MountNode, options?: MountOptions): Remover;
    /// Shows a native Discord in-app notification banner at the top of the screen, or in the
    /// bottom right corner on desktop, under the plugin's name. Desktop shows the three newest at
    /// once and the others after one is closed. When Discord's window is not in front (behind
    /// another window, minimized, or in the tray), desktop also shows the title and body as an OS
    /// notification (a Windows toast, else a tray balloon). Returns a function that dismisses it early.
    notify(options: NotifyOptions): () => void;
    /// Suppresses haptic feedback across the app (host `Haptics` calls and view haptic props on
    /// mobile; no-op on desktop). Absent on runtimes from before it. Call the returned function
    /// to re-enable haptics.
    disableHaptics?(): Remover;
    /// Open Android's file picker and save a TTF or OTF for this plugin. Resolves false on cancel.
    importFont?(): Promise<boolean>;
    /// Puts the imported font or Android's own face in place of Discord's UI font (gg sans), or
    /// leaves Discord's with "discord". Text drawn from then on uses it; text already on screen
    /// changes once Discord restarts, so a switch back to "discord" applies only then. The import
    /// stays saved, so "imported" can be picked again later. Resolves true once applied.
    setDefaultFont?(selection: "discord" | "system" | "imported"): Promise<boolean>;
    /// Relaunches Discord (Android only), and throws if it could not.
    restart?(): void;
    /// A panel above the account row at the foot of the channel list: `title` over `subtitle`,
    /// then `buttons` spread across its width. Draw it anew with `update`, or pass `null` to
    /// hide it until the next `update`. Only Desktop Phoenix draws it; elsewhere it does
    /// nothing.
    addUserPanel(panel: UserPanel): UserPanelHandle;
    /// Draws `before` above and `after` below a view Discord renders, found on each build by its
    /// Rust type: a full path like `discord_desktop::ui::user_panel_view::PanelView`, or its last
    /// segments when they name one type (`user_panel_view::PanelView`). `hidden` keeps the view
    /// from drawing. The rows go first and last inside the view's own root when that is a div,
    /// which keeps its place; a view of fixed size can clip them. Throws when the name matches no
    /// view, or several. Desktop Phoenix on x86-64 only.
    patchView?(name: string, patch: ViewPatch): ViewPatchHandle;
    /// Copies `text` to the device clipboard.
    copy(text: string): void;
    /// Opens an `https://`, `http://` or `discord://` link in the default browser, or a Spotify
    /// URI (`spotify:` then letters, digits and colons) in Spotify, and throws for anything else.
    /// Links off Discord and Spotify URIs need `http`. Desktop only for now.
    openUrl?(url: string): void;
    /// Writes `html` as `<name>.html` into this plugin's own exports folder
    /// (`<FourCord home>\exports\<plugin id>\`) and opens it in the default browser. `name` is
    /// 1-64 chars of [A-Za-z0-9_-]; throws for another name, for `html` over 16 MB, or when the
    /// file can't be written. Returns the file's path. Desktop Windows only; absent elsewhere.
    /// Without `http`, the page gets a CSP that blocks network access except Discord's image CDN.
    /// That confinement is best-effort: it stops fetches, images and form posts, but not the page
    /// navigating itself (or opening a link) to another site.
    openHtml?(name: string, html: string): string;
    /// A short message at the bottom of the screen, in a banner at the top on iOS, or in a banner
    /// in the bottom right corner on desktop.
    toast(text: string): void;
  }

  interface ViewPatch {
    before?: Rendered;
    after?: Rendered;
    hidden?: boolean;
  }

  /// Removes the patch; `update` draws it anew.
  interface ViewPatchHandle {
    (): void;
    update(patch: ViewPatch): void;
  }

  interface CommandInfo {
    name: string;
    description: string;
    plugin: string;
  }

  /// One value a command takes. Desktop lists it as an option in Discord's command UI; mobile
  /// reads it from the words typed after `/name` (a `"quoted run"` counts as one word, a choice
  /// goes by its name or value, and a last `text` option takes the rest of the line).
  interface CommandOption {
    /// Lowercase, without spaces, at most 32 characters.
    name: string;
    description?: string;
    /// `text` when left out (`string` is the same). `mentionable` takes a user or a role, and
    /// `attachment` a file, which desktop asks for with a file picker once the command runs and
    /// which can't be typed on mobile.
    type?:
      | "text"
      | "string"
      | "integer"
      | "number"
      | "boolean"
      | "user"
      | "channel"
      | "role"
      | "mentionable"
      | "attachment";
    /// Required options come before optional ones.
    required?: boolean;
    /// The only values a `text`, `integer` or `number` option takes, at most 25, listed by name.
    choices?: { name: string; value: string | number }[];
    /// Bounds on an `integer` or `number` option.
    minValue?: number;
    maxValue?: number;
    /// Bounds on a `text` option's length, in characters.
    minLength?: number;
    maxLength?: number;
    /// The channel types a `channel` option takes, any when left out, as Discord numbers them
    /// (0 text, 2 voice, 4 category, 5 announcement, ...).
    channelTypes?: number[];
    /// Values for a `text` option without `choices` while `typed` is in it, which desktop lists
    /// as its choices (the first 25, and only those that come within 2 seconds). Each is shown
    /// by `name` and fills in `value`. `ctx.subcommand` names the subcommand the option is on.
    /// Mobile lists none and runs the command with what was typed.
    autocomplete?(
      typed: string,
      ctx: CommandContext,
    ): CommandSuggestion[] | Promise<CommandSuggestion[]>;
  }

  /// A value `autocomplete` offers, shown by `name`.
  interface CommandSuggestion {
    name: string;
    value: string | number;
  }

  /// A subcommand, run by its name after the command's: `/notes add ...`. Desktop lists each as
  /// its own command, `notes add`.
  interface Subcommand {
    /// Lowercase, without spaces, at most 32 characters.
    name: string;
    description?: string;
    options?: CommandOption[];
  }

  /// Subcommands under one name: `/notes config show`. Groups hold no groups.
  interface SubcommandGroup {
    name: string;
    description?: string;
    /// 1 to 25.
    subcommands: Subcommand[];
  }

  /// A file an `attachment` option was given, read locally and never uploaded.
  interface CommandFile {
    filename: string;
    contentType: string;
    data: Uint8Array;
  }

  /// What `execute` gets besides the `UiContext`, for a command declaring `options` or
  /// `subcommands`.
  interface CommandContext extends UiContext {
    /// The options' values by name: text, numbers and booleans as themselves, users, channels,
    /// roles and mentionables as id strings, and files as `CommandFile`. Options left out are
    /// missing.
    options?: Record<string, string | number | boolean | CommandFile>;
    /// The subcommand's name after its group's, like `["config", "show"]`, empty for a command
    /// without subcommands.
    subcommand?: string[];
  }

  /// Slash commands typed in the message box. Matching ones are listed first in Discord's `/`
  /// suggestions, and picking one fills in `/name `. Desktop lists them with Discord's built-in
  /// commands, in a FourCord section, with the declared `options` and none when a command
  /// declares none.
  interface Commands {
    /// `execute` runs when `/name ...` is sent, with the text after the name as `args` (the
    /// options' values in order, on desktop and for a command with subcommands) and the declared
    /// options in `ctx.options`. A command takes `options` or `subcommands`, not both, and every
    /// mistake in them throws here. Values that don't fit the options show why instead of
    /// running it. Return text to send that instead, or nothing (or a promise) to send nothing.
    /// `ctx.reply` shows text only to the user.
    register(options: {
      name: string;
      description?: string;
      icon?: Icon;
      options?: CommandOption[];
      /// 1 to 25 subcommands and groups.
      subcommands?: (Subcommand | SubcommandGroup)[];
      execute(
        args: string,
        ctx: CommandContext,
      ): string | { content: string } | void | Promise<unknown>;
    }): Remover;
    list(): CommandInfo[];
  }

  interface Stores {
    sql<Row = Record<string, unknown>>(query: string, ...args: unknown[]): Promise<Row[]>;
    /// Message `id` as Phoenix stores it, now and synchronously, or null: the live row the client last
    /// drew (about the last 500 messages shown), else its cache on disk. Unlike `sql` it can run in a
    /// hook that can't wait, like a delete's `before`. `channelId` may be null when it isn't known.
    message<Message = Record<string, unknown>>(channelId: string | null, id: string): Message | null;
  }

  interface FetchInit {
    method?: string;
    headers?: Record<string, string>;
    /// Anything but a string is sent as JSON.
    body?: string | object;
  }

  interface FetchResponse {
    readonly status: number;
    readonly ok: boolean;
    text(): string;
    json<T = unknown>(): T;
  }
}

declare const phoenix: Phoenix.Api;
