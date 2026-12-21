import { uniqueStrings } from "@openclaw/normalization-core/string-normalization";
import { createMemo, createSignal, Show } from "solid-js";
import { GATEWAY_OWNER_PROFILE_ID } from "../../../../packages/gateway-protocol/src/schema/user-profile-constants.js";
import type { ChannelPickerOption } from "../../components/solid/channel-picker.tsx";
import { Icon } from "../../components/solid/icon.tsx";
import {
  SettingsRow,
  SettingsSection,
  SettingsValue,
} from "../../components/solid/settings-ui.tsx";
import type { CronFormState } from "../../lib/cron/types.ts";
import { t } from "../../lib/reactive/i18n.ts";
import { CronSelect, CronInput, ToggleRow, FieldRow, errorIdForField } from "./view-fields.tsx";
import { DurationRow } from "./view-schedule.tsx";
import type { CronProps, CronPanelMode } from "./view-types.ts";
function buildChannelOptions(data: CronProps): ChannelPickerOption[] {
  return [
    { value: "last", label: "last", kind: "neutral" },
    ...uniqueStrings(data.channels.filter(Boolean)).map((value) => ({
      value,
      label:
        data.channelMeta?.find((entry) => entry.id === value)?.label ||
        data.channelLabels?.[value] ||
        value,
    })),
  ];
}
function DeliveryRows(
  props: CronProps & {
    isAgentTurn: boolean;
    selectedDeliveryMode: CronFormState["deliveryMode"];
    channelOptions: readonly ChannelPickerOption[];
  },
) {
  return (
    <>
      {props.selectedDeliveryMode === "announce" ? (
        <>
          <CronSelect
            {...props}
            field="deliveryChannel"
            label={t("cron.form.channel")}
            help={t("cron.form.channelHelp")}
            options={props.channelOptions}
            channel
          />
          <CronSelect
            {...props}
            field="deliveryTarget"
            label={t("cron.form.deliveryTarget")}
            help={
              props.form.deliveryTarget === "owner" ? t("cron.form.ownerTargetHelp") : undefined
            }
            options={[
              { value: "", label: t("cron.form.channelTarget") },
              { value: "owner", label: t("cron.form.ownerTarget") },
            ]}
          />
          <CronSelect
            {...props}
            field="deliveryDirectPolicy"
            label={t("cron.form.directPolicy")}
            help={t("cron.form.directPolicyHelp")}
            errorKey="deliveryDirectPolicy"
            options={[
              { value: "", label: t("cron.form.defaultPolicy") },
              { value: "allow", label: t("cron.form.allowDirect") },
              { value: "block", label: t("cron.form.blockDirect") },
            ]}
          />
          {props.isAgentTurn ? (
            <CronInput
              {...props}
              field="deliveryAccountId"
              label={t("cron.form.accountId")}
              help={t("cron.form.accountIdHelp")}
              list="cron-delivery-account-suggestions"
              placeholder="default"
            />
          ) : undefined}
        </>
      ) : undefined}
      {props.isAgentTurn ? (
        <ToggleRow
          {...props}
          field="payloadIncludeReasoning"
          label={t("cron.form.includeReasoning")}
        />
      ) : undefined}
      {props.selectedDeliveryMode !== "none" ? (
        <ToggleRow
          {...props}
          field="deliveryBestEffort"
          label={t("cron.form.bestEffortDelivery")}
          help={t("cron.form.bestEffortHelp")}
        />
      ) : undefined}
      <CronInput
        {...props}
        field="sessionKey"
        label={t("cron.form.sessionKey")}
        help={t("cron.form.sessionKeyHelp")}
        placeholder={t("cron.form.sessionKeyPlaceholder")}
      />
    </>
  );
}
const ADVANCED_FIELDS = [
  "timeoutSeconds",
  "triggerScript",
  "deliveryDirectPolicy",
  "failureAlertAfter",
  "failureAlertCooldownSeconds",
  "staggerAmount",
  "cronTz",
] as const;
export function Advanced(
  props: CronProps & {
    mode: CronPanelMode;
    isAgentTurn: boolean;
    selectedDeliveryMode: CronFormState["deliveryMode"];
  },
) {
  const channelOptions = createMemo(() => buildChannelOptions(props));
  const [open, setOpen] = createSignal(false);
  const hasAdvancedError = createMemo(() =>
    ADVANCED_FIELDS.some((field) => Boolean(props.fieldErrors[field])),
  );
  const showTriggerRows = () =>
    props.form.payloadKind === "script" ? props.form.triggerEnabled : props.status !== null;
  return (
    <details
      class="cron-advanced"
      open={hasAdvancedError() || open()}
      onToggle={(event) => setOpen(event.currentTarget.open)}
    >
      <summary class="cron-advanced__summary" data-test-id="cron-advanced">
        {t("cron.form.advanced")}
        <Icon name="chevronDown" />
        {props.form.triggerEnabled ? (
          <span class="cron-trigger-summary">
            <Icon name="gitBranch" /> {t("cron.form.triggerConfigured")}
          </span>
        ) : undefined}
      </summary>
      <div class="cron-advanced__sections">
        <SettingsSection title={t("cron.detail.generalSection")}>
          <CronInput
            {...props}
            field="description"
            label={t("cron.form.description")}
            placeholder={t("cron.form.descriptionPlaceholder")}
          />
          {props.mode === "create" ? (
            <ToggleRow {...props} field="enabled" label={t("cron.form.startEnabled")} />
          ) : undefined}
        </SettingsSection>
        {/* POLYMIND: the scheduler honours the prompt, schedule, active hours, model, project folder, permissions
            and the delivery target. Triggers, timeouts, failure alerts, time zones and similar options of the
            upstream editor have no effect here, so they are not offered. */}
        {props.selectedDeliveryMode === "announce" ? (
          <SettingsSection title={t("cron.form.advancedResults")}>
            <CronSelect
              {...props}
              field="deliveryChannel"
              label={t("cron.form.channel")}
              help={t("cron.form.channelHelp")}
              options={channelOptions()}
              channel
            />
          </SettingsSection>
        ) : undefined}
      </div>
    </details>
  );
}
function TriggerRows(props: CronProps) {
  const scriptPayload = () => props.form.payloadKind === "script";
  return (
    <>
      {props.status?.triggersEnabled !== true || scriptPayload() ? (
        <SettingsRow
          title={t("cron.form.conditionTrigger")}
          description={
            scriptPayload()
              ? t("cron.errors.triggerScriptPayloadUnsupported")
              : props.form.triggerEnabled
                ? t("cron.form.triggerDisabledConfigured")
                : t("cron.form.triggerDisabled")
          }
          control={
            props.form.triggerEnabled ? (
              <button
                type="button"
                class="btn btn--sm"
                onClick={() => props.onFormChange({ triggerEnabled: false })}
              >
                {t("cron.form.clearTrigger")}
              </button>
            ) : undefined
          }
        />
      ) : (
        <>
          <ToggleRow
            {...props}
            field="triggerEnabled"
            label={t("cron.form.conditionTrigger")}
            help={t("cron.form.conditionTriggerHelp")}
          />
          {props.form.triggerEnabled ? (
            <>
              <FieldRow
                label={t("cron.form.triggerScript")}
                controlId="cron-trigger-script"
                required
                help={t("cron.form.triggerScriptHelp")}
                error={props.fieldErrors.triggerScript}
                errorId={errorIdForField("triggerScript")}
                stacked
                wide
                control={
                  <textarea
                    id="cron-trigger-script"
                    class="settings-input cron-trigger-script mono"
                    rows="8"
                    spellcheck="false"
                    aria-invalid={props.fieldErrors.triggerScript ? "true" : "false"}
                    aria-describedby={
                      props.fieldErrors.triggerScript ? errorIdForField("triggerScript") : undefined
                    }
                    value={props.form.triggerScript}
                    onInput={(event) =>
                      props.onFormChange({ triggerScript: event.currentTarget.value })
                    }
                  />
                }
              />
              <ToggleRow
                {...props}
                field="triggerOnce"
                label={t("cron.form.triggerOnce")}
                help={t("cron.form.triggerOnceHelp")}
              />
            </>
          ) : undefined}
        </>
      )}
    </>
  );
}
function FailureAlertRows(
  props: CronProps & {
    channelOptions: readonly ChannelPickerOption[];
  },
) {
  return (
    <>
      <CronSelect
        {...props}
        field="failureAlertMode"
        label={t("cron.form.failureAlertSend")}
        options={[
          { value: "inherit", label: t("cron.form.failureAlertInherit") },
          { value: "disabled", label: t("cron.form.failureAlertDisabled") },
          { value: "custom", label: t("cron.form.failureAlertCustom") },
        ]}
      />
      {props.form.failureAlertMode === "custom" ? (
        <>
          <CronInput
            {...props}
            field="failureAlertAfter"
            label={t("cron.form.failureAlertAfter")}
            help={t("cron.form.failureAlertAfterHelp")}
            errorKey="failureAlertAfter"
            placeholder={t("cron.form.failureAlertInherit")}
          />
          <CronInput
            {...props}
            field="failureAlertCooldownSeconds"
            label={t("cron.form.failureAlertCooldown")}
            help={t("cron.form.failureAlertCooldownHelp")}
            errorKey="failureAlertCooldownSeconds"
            placeholder={t("cron.form.failureAlertInherit")}
          />
          <CronSelect
            {...props}
            field="failureAlertDeliveryMode"
            label={t("cron.form.failureAlertMode")}
            options={[
              { value: "", label: t("cron.form.failureAlertInherit") },
              { value: "announce", label: t("cron.form.failureAlertAnnounce") },
              { value: "webhook", label: t("cron.form.failureAlertWebhook") },
            ]}
          />
          <CronSelect
            {...props}
            field="failureAlertChannel"
            label={t("cron.form.failureAlertChannel")}
            options={props.channelOptions}
            channel
          />
          <CronInput
            {...props}
            field="failureAlertTo"
            label={t("cron.form.failureAlertTo")}
            help={t("cron.form.failureAlertToHelp")}
            list="cron-failure-alert-to-suggestions"
            placeholder={t("cron.form.failureAlertToPlaceholder")}
          />
          <CronInput
            {...props}
            field="failureAlertAccountId"
            label={t("cron.form.failureAlertAccountId")}
            placeholder={t("cron.form.failureAlertAccountPlaceholder")}
          />
        </>
      ) : undefined}
    </>
  );
}
