import { expect, test } from 'bun:test';
import { modpack_context_from_query, modpack_context_to_query } from './addon_wizard';

test('API modpack context reaches installation without an exact loader version', () => {
    for (const source of ['modrinth', 'curseforge'] as const) {
        const context = {
            source, versionId: source === 'modrinth' ? 'version-id' : '123:456',
            title: 'API pack', mcVersion: '1.21.1', loader: 'fabric', loaderVersion: '',
        };
        expect(modpack_context_from_query({ id: context.mcVersion, ...modpack_context_to_query(context) })).toEqual(context);
    }
});
