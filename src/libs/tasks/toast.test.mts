import { expect, test } from 'bun:test';
import { can_retry, register_retry, useNotificationStore } from '../notifications';

const store = useNotificationStore();
const start = (installId: string) => ({ kind: 'download', installId, versionId: '1.21', level: 'info' as const, title: '安装中' });

test('marking notifications read retains active and historical tasks', () => {
    store.pushNotification(start('read-task'));
    const before = store.notifications.value.length;
    store.markAllRead();
    expect(store.notifications.value.length).toBe(before);
    expect(store.notifications.value[0]?.read).toBe(true);
    store.pushNotification({ ...start('read-task'), level: 'success' });
    expect(store.notifications.value[0]?.read).toBe(false);
    expect(store.notifications.value[0]?.download?.finished).toBe(true);
});

test('retry revocation clears an already claimed reactive action', () => {
    const revoke = register_retry(p => p.installId === 'revoke-task', async () => {});
    store.pushNotification(start('revoke-task'));
    store.pushNotification({ ...start('revoke-task'), level: 'error' });
    const item = store.notifications.value[0]!;
    expect(can_retry(item)).toBe(true);
    revoke();
    expect(can_retry(item)).toBe(false);
});

test('retry revocation before reception cannot attach to a later event', () => {
    const revoke = register_retry(p => p.installId === 'unclaimed-task', async () => {});
    revoke();
    store.pushNotification(start('unclaimed-task'));
    expect(store.notifications.value[0]?.retry).toBeUndefined();
});

test('duplicate terminal and late start events cannot reopen a finished task', () => {
    store.pushNotification(start('finished-task'));
    store.pushNotification({ ...start('finished-task'), level: 'success' });
    const count = store.notifications.value.length;
    store.pushNotification({ ...start('finished-task'), level: 'error' });
    store.pushNotification(start('finished-task'));
    expect(store.notifications.value.length).toBe(count);
    expect(store.notifications.value[0]?.level).toBe('success');
});
