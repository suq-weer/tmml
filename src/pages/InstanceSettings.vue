<script setup lang="ts">
import { computed, onScopeDispose, ref, watch } from 'vue';
import { onBeforeRouteLeave, useRoute, useRouter } from 'vue-router';
import SettingsShell from '../components/SettingsShell.vue';
import SchemaFormCard from '../components/cards/SchemaFormCard.vue';
import { LAUNCH_SCHEMA, DISPLAY_SCHEMA } from '../libs/global_config';
import { flatten_fields, validate_field, type FormSchema } from '../libs/form_schema';
import { get_instance, update_instance, type InstanceInfo, type InstanceConfig } from '../libs/instance';
import { invalidateInstalledInstances } from '../libs/installed_instances';
import { list_local_javas, type JavaInstallation } from '../libs/jdk';
import '@mdui/icons/refresh.js';
import '@mdui/icons/coffee.js';
import '@mdui/icons/play-circle.js';
import '@mdui/icons/tune.js';
import '@mdui/icons/badge.js';

const route = useRoute();
const router = useRouter();
const instance = ref<InstanceInfo | null>(null);
const form = ref<InstanceType<typeof SchemaFormCard> | null>(null);
const formRevision = ref(0);
const values = ref<Record<string, unknown>>({});
const section = ref('identity');
const loading = ref(false);
const saving = ref(false);
const error = ref('');
const status = ref('');
const dirty = ref(false);
const javas = ref<JavaInstallation[]>([]);
const scanning = ref(false);
const nav = [{ id: 'identity', label: '实例信息', icon: 'badge' }, { id: 'java', label: 'Java 运行时', icon: 'coffee' }, { id: 'launch', label: '启动与运行', icon: 'play-circle' }, { id: 'display', label: '显示与游戏', icon: 'tune' }];
const identitySchema: FormSchema = { sections: [{ title: '实例信息', fields: [{ kind: 'text', key: 'name', label: '显示名称', required: true, full: true, desc: '修改显示名称，实例目录与标识保持稳定。' }] }] };
const javaSchema: FormSchema = { sections: [{ title: 'Java 运行时', fields: [{ kind: 'text', key: 'javaPath', label: 'Java 可执行文件路径', full: true, desc: '可以输入路径或从已安装运行时中选择；留空使用全局默认。' }] }] };
function instanceSchema(source: FormSchema): FormSchema {
  return { sections: source.sections.map(s => ({ ...s, desc: '仅修改当前实例；留空时使用全局默认值。', fields: s.fields.map(f => ({ ...f, key: f.key.replace(/^default(.)/, (_, c: string) => c.toLowerCase()), label: f.label.replace(/^默认/, ''), desc: f.desc?.replace(/新建实例时的默认/g, '此实例的') })) })) };
}
const schemas: Record<string, FormSchema> = { identity: identitySchema, java: javaSchema, launch: instanceSchema(LAUNCH_SCHEMA), display: instanceSchema(DISPLAY_SCHEMA) };
const schema = computed(() => schemas[section.value]);
const title = computed(() => nav.find(n => n.id === section.value)?.label ?? '实例设置');
let request = 0;
async function load(id = String(route.params.id)) {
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
watch(() => route.params.id, id => { if (typeof id === 'string') void load(id); }, { immediate: true });
onScopeDispose(() => { request++; });
function update(partial: Record<string, unknown>) { values.value = { ...values.value, ...partial }; dirty.value = true; status.value = ''; }
function changeSection(id: string) {
  if (form.value && !form.value.validate()) { error.value = form.value.firstError() ?? '请检查表单'; return; }
  section.value = id; error.value = '';
}
async function scan() {
  scanning.value = true;
  try { javas.value = await list_local_javas(); }
  catch (e) { error.value = String(e); }
  finally { scanning.value = false; }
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
    await invalidateInstalledInstances();
    return true;
  } catch (e) { error.value = `保存失败：${String(e)}`; return false; }
  finally { saving.value = false; }
}
// 离开设置时提交尚未保存的修改；失败则留在本页，保留输入。
onBeforeRouteLeave(async () => !saving.value && (!dirty.value || await save()));
</script>
<template>
  <SettingsShell :title="`${instance?.name ?? '实例'} · 专属设置`" description="与全局配置使用相同的设置界面；本页修改仅作用于此实例。" @back="router.back()">
    <template #navigation><mdui-list><mdui-list-subheader>当前实例</mdui-list-subheader><mdui-list-item v-for="item in nav" :key="item.id" clickable rounded :active="section === item.id" @click="changeSection(item.id)"><component :is="`mdui-icon-${item.icon}`" slot="icon" />{{ item.label }}</mdui-list-item></mdui-list></template>
    <p v-if="loading">正在读取实例配置…</p>
    <p v-if="error" class="error" role="alert">{{ error }}</p>
    <mdui-button v-if="!loading && !instance" @click="load()">重新读取</mdui-button>
    <template v-if="!loading && instance">
      <p class="instance-path">Minecraft {{ instance.versionId }} · {{ instance.path }}</p>
      <div :inert="saving">
      <SchemaFormCard ref="form" :key="`${instance.id}-${section}-${formRevision}`" :schema="schema" :title="title" :model-value="values" subtitle="保存后应用到此实例；离开页面时也会保存" @update:model-value="update" />
      <mdui-card v-if="section === 'java'" variant="outlined" class="runtime-card">
        <mdui-button variant="tonal" :loading="scanning" :disabled="scanning" @click="scan"><mdui-icon-refresh slot="icon" />扫描本机 Java</mdui-button>
        <p v-if="values.javaPath">当前：{{ values.javaPath }}</p>
        <mdui-list><mdui-list-item v-for="java in javas" :key="java.path" clickable :active="values.javaPath === java.path" @click="update({ javaPath: java.path }); formRevision++;">Java {{ java.version }} · {{ java.path }}</mdui-list-item></mdui-list>
        <mdui-button variant="text" @click="router.push('/settings/java')">管理或下载 Java</mdui-button>
      </mdui-card>
      </div>
      <div class="save-row"><mdui-button :loading="saving" :disabled="saving || !dirty" @click="save">保存修改</mdui-button><mdui-button variant="text" :disabled="saving || !dirty" @click="discard">撤销修改</mdui-button><span role="status">{{ dirty ? '有未保存的修改' : status }}</span></div>
    </template>
  </SettingsShell>
</template>
<style scoped>
.error { color: rgb(var(--mdui-color-error)); overflow-wrap: anywhere; }
.instance-path { margin: 0; color: rgb(var(--mdui-color-on-surface-variant)); overflow-wrap: anywhere; }
.runtime-card { display: block; padding: 16px; overflow-wrap: anywhere; }
.save-row { display: flex; align-items: center; gap: 12px; }
</style>
