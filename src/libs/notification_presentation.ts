import { PHASE_LABELS, type NotificationItem, type NotificationLevel } from './notifications';

export function notificationIcon(level: NotificationLevel): string {
    return ({ success: 'check-circle--outlined', warning: 'warning--outlined', error: 'error--outlined', info: 'info--outlined' })[level];
}

export function formatBytes(n: number): string {
    if (n >= 1024 ** 3) return (n / 1024 ** 3).toFixed(2) + ' GB';
    if (n >= 1024 ** 2) return (n / 1024 ** 2).toFixed(2) + ' MB';
    if (n >= 1024) return (n / 1024).toFixed(1) + ' KB';
    return n + ' B';
}

/** 收缩态保留原即时进度说明，与通知页的阶段明细相互独立。 */
export function notificationSummary(item: NotificationItem): string {
    const d = item.jdk ?? item.download;
    if (!d) return item.message ?? '';
    if (d.finished) return d.message ?? item.message ?? '下载完成';
    if (item.jdk?.phase === 'extract') return '正在解压并安装…';
    let summary = item.download
        ? `${PHASE_LABELS[item.download.phase]} | 文件 ${item.download.index}/${item.download.count}`
        : '下载中';
    summary += ` | ${formatBytes(d.bytesDone)}/${formatBytes(d.bytesTotal)}`;
    if (d.speed > 0) summary += ` | ${formatBytes(d.speed)}/s`;
    return summary;
}
