export type InstalledCategory = 'mods' | 'resourcepacks' | 'shaderpacks' | 'saves' | 'screenshots';

export interface RemoteResource {
  source: 'modrinth' | 'curseforge';
  projectId: string;
  title: string;
  iconUrl: string | null;
  previewUrl: string | null;
  authors: string[];
  tags: string[];
  url: string;
  updateVersion: string | null;
  updateVersionId?: string | null;
  localVersion?: string | null;
}

export interface InstanceContentContext {
  gameVersion: string;
  loader: string | null;
  isModpack: boolean;
}

export interface InstalledEntry {
  name: string;
  path: string;
  size: number | null;
  modified: number | null;
  kind: 'file' | 'directory';
  metadata: Record<string, string>;
  remote?: RemoteResource | null;
  locked?: boolean;
}

export type InstalledSortKey = 'name' | 'folder' | 'size' | 'modified' | 'authors' | 'version' | 'tags';
export type SortDirection = 'asc' | 'desc';

/** 去掉分类目录及文件名，保留实例内的子目录层级。 */
export function entry_folder(entry: InstalledEntry): string {
  return entry.path.split('/').slice(1, -1).join('/');
}

export function resource_name(entry: InstalledEntry): string {
  return entry.remote?.title || entry.metadata.name || entry.name;
}

export function resource_authors(entry: InstalledEntry): string[] {
  return entry.remote?.authors.length ? entry.remote.authors : split_metadata(entry.metadata.authors);
}

export function resource_tags(entry: InstalledEntry): string[] {
  return entry.remote?.tags.length ? entry.remote.tags : split_metadata(entry.metadata.tags);
}

export function resource_local_version(entry: InstalledEntry): string | null {
  return entry.metadata.version?.trim() || entry.remote?.localVersion?.trim() || null;
}

function split_metadata(text: string | undefined): string[] {
  return [...new Set((text ?? '').split(/[,，]/).map(value => value.trim()).filter(Boolean))];
}

function entry_sort_value(entry: InstalledEntry, key: InstalledSortKey): string | number | null {
  switch (key) {
    case 'folder': return entry_folder(entry);
    case 'name': return resource_name(entry);
    case 'authors': return resource_authors(entry).join(', ') || null;
    case 'version': return resource_local_version(entry);
    case 'tags': return resource_tags(entry).join(', ') || null;
    default: return entry[key];
  }
}

/** 排序时把 null（后端无法读取）排在最后，不参与数值比较。 */
export function sort_entries(entries: readonly InstalledEntry[], key: InstalledSortKey, direction: SortDirection): InstalledEntry[] {
  const factor = direction === 'asc' ? 1 : -1;
  return entries
    .map((entry, index) => ({ entry, index }))
    .sort((a, b) => {
      const av = entry_sort_value(a.entry, key);
      const bv = entry_sort_value(b.entry, key);
      if (av === null && bv === null) return a.index - b.index;
      if (av === null) return 1;
      if (bv === null) return -1;
      const order = typeof av === 'string' || typeof bv === 'string'
        ? String(av).localeCompare(String(bv), 'zh-CN', { numeric: true, sensitivity: 'base' })
        : Number(av) - Number(bv);
      return order !== 0 ? order * factor : a.index - b.index;
    })
    .map(({ entry }) => entry);
}

export function format_size(bytes: number | null): string {
  if (bytes === null || !Number.isFinite(bytes) || bytes < 0) return '—';
  if (bytes < 1024) return `${bytes} B`;
  const units = ['KB', 'MB', 'GB', 'TB'];
  let value = bytes / 1024;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) { value /= 1024; unit += 1; }
  return `${value >= 100 ? value.toFixed(0) : value >= 10 ? value.toFixed(1) : value.toFixed(2)} ${units[unit]}`;
}

const pad = (n: number) => String(n).padStart(2, '0');

/** modified 为 Unix 毫秒；null 表示后端未提供（展示为 —）。 */
export function format_modified(ms: number | null): string {
  if (ms === null || !Number.isFinite(ms)) return '—';
  const d = new Date(ms);
  if (Number.isNaN(d.getTime())) return '—';
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

/** metadata 值可能是 Unix 毫秒字符串、ISO 字符串或普通文本，统一格式化后展示。 */
export function format_timestamp_value(raw: string): string | null {
  const text = raw.trim();
  if (!text) return null;
  if (/^\d{10,}$/.test(text)) return format_modified(Number(text));
  const parsed = Date.parse(text);
  return Number.isNaN(parsed) ? null : format_modified(parsed);
}

/** data URL 只用于 <img>，不在元数据文本里暴露 base64。 */
export function is_image_data_url(value: string | undefined): value is string {
  return typeof value === 'string' && /^data:image\/[a-z0-9.+-]+(;[^,]*)?,/i.test(value.trim());
}

/** 是否值得作为图片展示：data URL 或站点/本地绝对图片地址；拒绝 javascript: 等协议。 */
export function is_renderable_image(value: string | undefined): value is string {
  if (typeof value !== 'string') return false;
  const text = value.trim();
  return is_image_data_url(text) || /^https?:\/\//i.test(text) || /^\/(?!\/)[^\s]*\.(png|jpe?g|gif|webp|bmp|svg)(\?.*)?$/i.test(text);
}

export const META_LABELS: Record<string, string> = {
  modId: '模组 ID',
  name: '名称',
  version: '版本',
  authors: '作者',
  description: '简介',
  loader: '加载器',
  packFormat: '资源包格式',
  supportedFormats: '支持的格式',
  levelName: '存档名称',
  versionName: '游戏版本',
  lastPlayed: '最后游玩',
  sizeOnDisk: '占用空间',
  width: '宽度',
  height: '高度',
  format: '格式',
  icon: '图标',
  shaderConfig: '光影包配置',
  tags: '标签',
};

export interface MetaRow { key: string; label: string; value: string; image: string | null }

export interface MetaGroup { title: string; rows: MetaRow[] }

function meta_rows(metadata: Record<string, string>): MetaRow[] {
  return Object.entries(metadata)
    .filter(([, raw]) => typeof raw === 'string' && raw.trim() !== '')
    .map(([key, raw]) => {
      const value = raw.trim();
      if (key === 'icon' || is_image_data_url(value)) return { key, label: META_LABELS[key] ?? key, value: is_image_data_url(value) ? '' : value, image: is_renderable_image(value) ? value : null };
      if (key === 'lastPlayed') return { key, label: META_LABELS[key] ?? key, value: format_timestamp_value(value) ?? value, image: null };
      return { key, label: META_LABELS[key] ?? key, value, image: null };
    });
}

/** 把元数据分组展示：核心信息在上，其余字段按原样追加；图标单独由预览区渲染。 */
export function meta_groups(category: InstalledCategory, metadata: Record<string, string>): MetaGroup[] {
  const rows = meta_rows(metadata);
  const primary = category === 'mods'
    ? ['modId', 'name', 'version', 'authors', 'loader']
    : category === 'resourcepacks' || category === 'shaderpacks'
      ? ['packFormat', 'supportedFormats']
      : category === 'saves'
        ? ['levelName', 'versionName', 'lastPlayed', 'sizeOnDisk']
        : ['width', 'height'];
  const info = primary.map(key => rows.find(row => row.key === key)).filter((row): row is MetaRow => !!row);
  const description = rows.find(row => row.key === 'description' && !info.some(row => row.key === 'description'));
  const shaderConfig = category === 'shaderpacks' ? rows.find(row => row.key === 'shaderConfig') : undefined;
  const used = new Set(info.map(row => row.key));
  if (shaderConfig) used.add(shaderConfig.key);
  if (description) used.add(description.key);
  const rest = rows.filter(row => !used.has(row.key) && row.key !== 'icon' && row.image === null);
  const groups: MetaGroup[] = [];
  if (info.length) groups.push({ title: '概要', rows: info });
  if (description) groups.push({ title: '简介', rows: [description] });
  if (shaderConfig) groups.push({ title: '光影包配置', rows: [shaderConfig] });
  if (rest.length) groups.push({ title: '其他信息', rows: rest });
  return groups;
}

/** 预览图优先 metadata.icon；screenshots 类由调用方传入已读取的 data URL。 */
export function preview_image(entry: InstalledEntry, override?: string | null): string | null {
  if (is_renderable_image(override ?? undefined)) return override!.trim();
  const icon = entry.metadata.icon;
  return is_renderable_image(icon) ? icon.trim() : null;
}

export const CATEGORY_META: Record<InstalledCategory, { label: string; empty: string; empty_hint: string; icon: string; noun: string }> = {
  mods: { label: 'Mods', icon: 'extension', noun: '模组', empty: '还没有安装模组', empty_hint: '把模组文件放进实例的 mods 目录，或从内容下载页安装后刷新。' },
  resourcepacks: { label: '资源包', icon: 'palette', noun: '资源包', empty: '还没有资源包', empty_hint: '把资源包放进 resourcepacks 目录，或从内容下载页安装后刷新。' },
  shaderpacks: { label: '光影包', icon: 'blur-on', noun: '光影包', empty: '还没有光影包', empty_hint: '把光影包放进 shaderpacks 目录后点击刷新。' },
  saves: { label: '存档', icon: 'terrain', noun: '存档', empty: '还没有存档', empty_hint: '去游戏里创建一个世界、留下一段冒险，存档就会出现在这里。' },
  screenshots: { label: '截图', icon: 'photo-library', noun: '截图', empty: '还没有截图', empty_hint: '去游戏里多走走，遇到想留住的景色时按 F2 截图。' },
};

export const INSTALLED_CATEGORIES: InstalledCategory[] = ['mods', 'resourcepacks', 'shaderpacks', 'saves', 'screenshots'];
