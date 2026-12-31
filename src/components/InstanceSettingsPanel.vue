<script setup lang="ts">
import { computed, onScopeDispose, ref, watch } from 'vue';
import { useRouter } from 'vue-router';
import InstanceInstalledPanel from './InstanceInstalledPanel.vue';
import { ADDON_INSTANCE_KEY, addon_context_to_query } from '../libs/addon_wizard';
import { UPGRADE_PATH_KEY, UPGRADE_VERSION_KEY } from '../libs/content_upgrade';
import type { InstalledCategory, InstalledEntry } from '../libs/instance_installed';
import JavaRuntimePicker from './JavaRuntimePicker.vue';
import SchemaFormCard from './cards/SchemaFormCard.vue';
import { LAUNCH_SCHEMA, DISPLAY_SCHEMA } from '../libs/global_config';
import { flatten_fields, validate_field, type FormSchema } from '../libs/form_schema';
import { delete_instance, get_instance, update_instance, type InstanceInfo, type InstanceConfig } from '../libs/instance';
import { invalidateInstalledInstances } from '../libs/installed_instances';
import '@mdui/icons/coffee.js';
import '@mdui/icons/inventory-2.js';
import '@mdui/icons/settings.js';
import '@mdui/icons/play-circle.js';
import '@mdui/icons/tune.js';
import '@mdui/icons/badge.js';
import '@mdui/icons/monitor-heart.js';
import { is_terminal, launch_backend, useRunningStore, type RunningSession } from '../libs/running';

const props = defineProps<{ session: RunningSession }>();
const emit = defineEmits<{ deleted: []; saved: [name: string]; collapse: [] }>();
const { sessions } = useRunningStore();
const launching = ref(false);
const deleting = ref(false);
const deleteBusy = ref(false);
const deleteError = ref('');
const deletionCompleted = ref(false);
const running = computed(() => sessions.value.some(s => s.instance.id === props.session.instance.id && !is_terminal(s.status)));
const locked = computed(() => saving.value || launching.value || deleteBusy.value || deletionCompleted.value);
const router = useRouter();
const instance = ref<InstanceInfo | null>(null);
const form = ref<InstanceType<typeof SchemaFormCard> | null>(null);
const formRevision = ref(0);
const values = ref<Record<string, unknown>>({});
type Destination = 'state' | 'settings' | 'installed';
const destination = ref<Destination>('state');
const section = ref('identity');
const loading = ref(false);
const saving = ref(false);
const error = ref('');
const status = ref('');
const dirty = ref(false);
const nav = [{ id: 'identity', label: '实例与信息', icon: 'badge' }, { id: 'java', label: 'Java 运行时', icon: 'coffee' }, { id: 'launch', label: '启动与运行', icon: 'play-circle' }, { id: 'display', label: '显示与游戏', icon: 'tune' }];
const identitySchema: FormSchema = { sections: [{ title: '实例与信息', fields: [{ kind: 'text', key: 'name', label: '显示名称', required: true, full: true, desc: '修改显示名称，实例目录与标识保持稳定。' }] }] };
const javaSchema: FormSchema = { sections: [{ title: 'Java 运行时', fields: [{ kind: 'text', key: 'javaPath', label: 'Java 可执行文件路径', full: true, desc: '可以输入路径或从已安装运行时中选择；留空使用全局默认。' }] }] };
function instanceSchema(source: FormSchema): FormSchema {
  return { sections: source.sections.map(s => ({ ...s, desc: '仅修改当前实例；留空时使用全局默认值。', fields: s.fields.map(f => ({ ...f, key: f.key.replace(/^default(.)/, (_, c: string) => c.toLowerCase()), label: f.label.replace(/^默认/, ''), desc: f.desc?.replace(/新建实例时的默认/g, '此实例的') })) })) };
}
const schemas: Record<string, FormSchema> = { identity: identitySchema, java: javaSchema, launch: instanceSchema(LAUNCH_SCHEMA), display: instanceSchema(DISPLAY_SCHEMA) };
const schema = computed(() => schemas[section.value]);
const title = computed(() => nav.find(n => n.id === section.value)?.label ?? '实例设置');
const canLaunch = computed(() => !!instance.value && !loading.value && !locked.value && !running.value && !deleting.value);
const canDelete = computed(() => canLaunch.value);
let request = 0;
async function load(id = props.session.instance.id) {
  const current = ++request;
  loading.value = true; error.value = ''; dirty.value = false;
  try {
    const info = await get_instance(id);
    if (current !== request) return;
    if (!info) throw new Error('此实例不存在或已被删除');
    instance.value = info;
    values.value = { ...info.config, name: info.name, javaPath: info.config.javaPath ?? '' };
  } catch (e) { if (current === request) { instance.value = null; error.value = String(e); } }
  finally { if (current === request) loading.value = false; }
}
watch(() => props.session.instance.id, id => { void load(id); }, { immediate: true });
onScopeDispose(() => { request++; });
function update(partial: Record<string, unknown>) { values.value = { ...values.value, ...partial }; dirty.value = true; status.value = ''; }
function changeDestination(event: Event) {
  if (event.target !== event.currentTarget) return;
  const rail = event.currentTarget as HTMLElement & { value?: Destination };
  if (!rail.value) return;
  if (rail.value === destination.value) return;
  if (locked.value || deleting.value || (form.value && !form.value.validate())) {
    error.value = form.value?.firstError() ?? '请等待当前操作完成';
    rail.value = destination.value;
    return;
  }
  destination.value = rail.value;
}
function changeSection(event: Event) {
  if (event.target !== event.currentTarget) return;
  const tabs = event.currentTarget as HTMLElement & { value: string };
  if (locked.value || (form.value && !form.value.validate())) {
    error.value = form.value?.firstError() ?? '请等待当前操作完成';
    tabs.value = section.value;
    return;
  }
  section.value = tabs.value;
  error.value = '';
}
function discard() {
  if (!instance.value) return;
  values.value = { ...instance.value.config, name: instance.value.name, javaPath: instance.value.config.javaPath ?? '' };
  dirty.value = false; error.value = ''; status.value = ''; formRevision.value++;
}
async function save(): Promise<boolean> {
  if (!instance.value || saving.value) return false;
  if (form.value && !form.value.validate()) { error.value = form.value.firstError() ?? '请检查表单'; return false; }
  for (const form of Object.values(schemas)) {
    for (const field of flatten_fields(form)) {
      const message = validate_field(field, values.value[field.key], field.kind === 'number' && values.value[field.key] != null ? String(values.value[field.key]) : undefined);
      if (message) { error.value = `${field.label}：${message}`; return false; }
    }
  }
  saving.value = true; error.value = ''; status.value = '';
  try {
    const v = values.value;
    const config: InstanceConfig = {
      javaPath: String(v.javaPath ?? '').trim() || null,
      jvmArgs: v.jvmArgs as string[], gameArgs: v.gameArgs as string[],
      launchCommandPrefix: v.launchCommandPrefix as string[], launchCommandSuffix: v.launchCommandSuffix as string[],
      width: v.width as number | undefined, height: v.height as number | undefined,
    };
    instance.value = await update_instance(instance.value.id, String(v.name).trim(), config);
    dirty.value = false; status.value = '已保存';
    emit('saved', instance.value.name);
    await invalidateInstalledInstances();
    return true;
  } catch (e) { error.value = `保存失败：${String(e)}`; return false; }
  finally { saving.value = false; }
}
// Island 收起或切换时保存；校验或写入失败时保留当前面板与输入。
async function beforeLeave() {
  if (locked.value || deleting.value) return false;
  const allowed = !dirty.value || await save();
  if (!allowed) destination.value = 'settings';
  return allowed;
}
async function launch() {
  if (!canLaunch.value || !await beforeLeave() || !instance.value) return;
  launching.value = true;
  try { await launch_backend({ ...instance.value, icon: props.session.instance.icon }); destination.value = 'state'; }
  catch (e) { error.value = `启动失败：${String(e)}`; destination.value = 'settings'; }
  finally { launching.value = false; }
}
function requestDelete() {
  if (!canDelete.value) return;
  deleteError.value = '';
  deleting.value = true;
}
async function confirmDelete() {
  if (locked.value || !instance.value) return;
  if (running.value) { deleteError.value = '请先停止此实例的游戏会话，再删除实例。'; return; }
  deleteBusy.value = true;
  try {
    await delete_instance(instance.value.id);
    dirty.value = false;
    deletionCompleted.value = true;
    deleting.value = false;
    deleteBusy.value = false;
    await invalidateInstalledInstances();
  } catch (e) { deleteError.value = String(e); }
  finally { deleteBusy.value = false; }
}
function onDeleteClosed() {
  if (!deletionCompleted.value) return;
  deletionCompleted.value = false;
  emit('deleted');
}
async function manageJava() {
  if (await beforeLeave()) { emit('collapse'); void router.push('/settings/java'); }
}
async function downloadContent(routeName: string) {
  if (!await beforeLeave()) return;
  emit('collapse');
  void router.push({ name: routeName });
}
async function upgradeContent(entry: InstalledEntry, category: InstalledCategory) {
  const kind = category === 'mods' ? 'mod' : category === 'resourcepacks' ? 'resourcepack' : category === 'shaderpacks' ? 'shader' : null;
  const remote = entry.remote;
  if (!kind || entry.locked || !remote?.updateVersionId || !await beforeLeave()) return;
  emit('collapse');
  void router.push({ path: '/addon/version', query: {
    ...addon_context_to_query({ source: remote.source, kind, projectId: remote.projectId, title: remote.title, iconUrl: remote.iconUrl ?? '', author: remote.authors.join(', ') }),
    [ADDON_INSTANCE_KEY]: props.session.instance.id,
    [UPGRADE_PATH_KEY]: entry.path, [UPGRADE_VERSION_KEY]: remote.updateVersionId,
  } });
}
defineExpose({ beforeLeave, launch, canLaunch, launching });
</script>
<template>
  <div class="instance-navigation">
    <mdui-navigation-rail contained divider alignment="start" :value="destination" aria-label="实例导航" @change="changeDestination">
      <mdui-navigation-rail-item value="state"><mdui-icon-monitor-heart slot="icon" />实例状态</mdui-navigation-rail-item>
      <mdui-navigation-rail-item value="settings"><mdui-icon-settings slot="icon" />设置</mdui-navigation-rail-item>
      <mdui-navigation-rail-item value="installed"><mdui-icon-inventory-2 slot="icon" />实例内容</mdui-navigation-rail-item>
    </mdui-navigation-rail>
    <section v-show="destination === 'state'" class="state-panel" aria-label="实例状态"><slot name="state" /></section>
    <mdui-tabs v-if="destination === 'settings'" class="instance-tabs" :value="section" variant="primary" placement="top-start" @change="changeSection">
      <mdui-tab v-for="item in nav" :key="item.id" :value="item.id" :disabled="locked">
        <component :is="`mdui-icon-${item.icon}`" slot="icon" />{{ item.label }}
      </mdui-tab>
      <mdui-tab-panel v-for="item in nav" :key="item.id" slot="panel" :value="item.id" class="settings-panel">
        <template v-if="section === item.id">
          <p v-if="loading">正在读取实例配置…</p>
          <p v-if="error" class="error" role="alert">{{ error }}</p>
          <mdui-button v-if="!loading && !instance" @click="load()">重新读取</mdui-button>
          <template v-if="!loading && instance">
            <p class="instance-path">Minecraft {{ instance.versionId }} · {{ instance.path }}</p>
            <div :inert="locked">
              <SchemaFormCard :ref="el => form = el as InstanceType<typeof SchemaFormCard> | null" :key="`${instance.id}-${section}-${formRevision}`" :schema="schema" :title="title" :model-value="values" subtitle="保存后应用到此实例；收起或切换 Island 时也会保存" @update:model-value="update" />
              <template v-if="section === 'java'">
                <JavaRuntimePicker class="runtime-picker" instance-mode :model-value="String(values.javaPath ?? '')" @update:model-value="path => { update({ javaPath: path }); formRevision++; }" />
                <mdui-button variant="text" @click="manageJava">管理或下载 Java</mdui-button>
              </template>
            </div>
            <div class="save-row"><mdui-button :loading="saving" :disabled="locked || !dirty" @click="save">保存修改</mdui-button><mdui-button variant="text" :disabled="locked || !dirty" @click="discard">撤销修改</mdui-button><span role="status">{{ dirty ? '有未保存的修改' : status }}</span></div>
            <div v-if="item.id === 'identity'" class="delete-row">
              <mdui-button class="danger-button" variant="text" :disabled="!canDelete" @click="requestDelete">删除实例</mdui-button>
            </div>
          </template>
        </template>
      </mdui-tab-panel>
    </mdui-tabs>
    <InstanceInstalledPanel v-if="destination === 'installed'" :instance-id="session.instance.id" class="installed-panel" @download="downloadContent" @upgrade="upgradeContent" />
  </div>
  <mdui-dialog :open="deleting" headline="删除实例？" :close-on-overlay-click="!deleteBusy" :close-on-esc="!deleteBusy" @close="!deleteBusy && (deleting = false)" @closed="onDeleteClosed">
    <p>将永久删除「{{ instance?.name }}」的实例目录，包括存档、模组与专属配置。此操作无法撤销。</p>
    <p v-if="deleteError" class="error" role="alert">{{ deleteError }}</p>
    <mdui-button slot="action" variant="text" :disabled="deleteBusy" @click="deleting = false">取消</mdui-button>
    <mdui-button slot="action" :loading="deleteBusy" :disabled="deleteBusy" @click="confirmDelete">确认删除</mdui-button>
  </mdui-dialog>
</template>
<style scoped>
.instance-navigation { position: relative; display: flex; flex: 1; min-height: 0; min-width: 0; }
.instance-navigation > mdui-navigation-rail { position: static; box-sizing: border-box; flex: 0 0 81px; padding-inline: 8px; overflow-y: auto; background: transparent; }
.instance-tabs, .state-panel, .installed-panel { flex: 1; min-width: 0; min-height: 0; margin-inline-start: 12px; }
.instance-tabs::part(container) { background: transparent; }
mdui-tab { flex-shrink: 0; }
.state-panel { flex: 1 1 0; min-height: 0; overflow: hidden; }
.settings-panel { height: 100%; overflow-y: auto; box-sizing: border-box; padding: 16px 0; }
.error { color: rgb(var(--mdui-color-error)); overflow-wrap: anywhere; }
.instance-path { margin: 0 0 12px; color: rgb(var(--mdui-color-on-surface-variant)); overflow-wrap: anywhere; }
.runtime-picker { margin-top: 16px; }
.save-row { display: flex; align-items: center; flex-wrap: wrap; gap: 12px; margin: 12px 0; }
.delete-row { margin-top: 24px; padding-top: 12px; border-top: 1px solid rgb(var(--mdui-color-outline-variant)); }
.danger-button { --mdui-color-primary: var(--mdui-color-error); }
@media (max-width: 600px) {
  .instance-navigation > mdui-navigation-rail { flex-basis: 64px; padding-inline: 3px; }
  .instance-tabs, .state-panel, .installed-panel { margin-inline-start: 8px; }
}
</style>
