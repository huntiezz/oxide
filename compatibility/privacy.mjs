// Source-level overlay for the pinned desktop build. Drop collectors
// at their entry points, preserve the public API shape, and retain no device
// identifiers. This does not sandbox third-party extensions or their network I/O.
import { readFileSync as read } from 'node:fs';

export function applyPrivacy({ replace, range, defaults, moduleBody }) {
    const base='src/vs/platform/';
    const workbench='src/vs/workbench/';
    const telemetry=base+'telemetry/common/telemetryService.ts';
    const common=base+'telemetry/common/telemetryUtils.ts';
    const app='src/vs/code/electron-main/app.ts';
    const main='src/mainImpl.ts';
    const extensions=workbench+'contrib/extensions/browser/extensions.contribution.ts';

    replace(telemetry,"'default': TelemetryConfiguration.ON","'default': TelemetryConfiguration.OFF");
    defaults(telemetry,"[TELEMETRY_OLD_SETTING_ID]:","'default': true","'default': false");
    defaults(telemetry,"'telemetry.feedback.enabled':","default: true","default: false");
    defaults(workbench+'electron-browser/desktop.contribution.ts',
        "'telemetry.enableCrashReporter':","'default': true","'default': false");
    defaults(workbench+'services/assignment/common/assignmentService.ts',
        "'workbench.enableExperiments':","'default': true","'default': false");
    defaults(workbench+'contrib/welcomeGettingStarted/browser/gettingStarted.contribution.ts',
        "'workbench.welcomePage.experimentalOnboarding':",'default: true','default: false');
    defaults(workbench+'contrib/chat/browser/chat.shared.contribution.ts',
        '[ChatAIDisabledSettingId]:','default: false','default: true');
    defaults(extensions,"'extensions.autoCheckUpdates':",'default: true','default: false');
    defaults(extensions,"'extensions.autoUpdate':","default: 'on'","default: 'off'");
    replace(base+'environment/common/environmentService.ts',
        "get disableTelemetry(): boolean { return !!this.args['disable-telemetry']; }",
        'get disableTelemetry(): boolean { return true; }');

    // Keep the signatures used by the desktop renderer, language hosts and
    // CLI. Even an imported settings.json that opts in cannot activate them.
    range(common,'export function supportsTelemetry(', 'export interface Properties {', [
        'export function supportsTelemetry(_product: IProductService, _environment: IEnvironmentService): boolean { return false; }',
        'export function isLoggingOnly(_product: IProductService, _environment: IEnvironmentService): boolean { return false; }',
        'export function getTelemetryLevel(_configuration: IConfigurationService): TelemetryLevel { return TelemetryLevel.NONE; }',
        '', ''
    ].join('\n'));
    replace(common,'TelemetryConfiguration, TelemetryLevel, TELEMETRY_CRASH_REPORTER_SETTING_ID, TELEMETRY_OLD_SETTING_ID, TELEMETRY_SETTING_ID','TelemetryLevel');
    replace(common,"import { URI } from '../../../base/common/uri.js';",
        "import { URI } from '../../../base/common/uri.js';\nimport { generateUuid } from '../../../base/common/uuid.js';");
    for (const id of ['machineId','sessionId','sqmId','devDeviceId']) {
        replace(common,"readonly "+id+" = 'someValue."+id+"';","readonly "+id+" = generateUuid();");
    }
    replace(common,"readonly firstSessionDate = 'someValue.firstSessionDate';",
        "readonly firstSessionDate = new Date().toISOString();");
    moduleBody('src/vs/base/node/id.ts','import { networkInterfaces }',[
        "import { generateUuid } from '../common/uuid.js';",
        'const machine = generateUuid(), sqm = generateUuid(), device = generateUuid();',
        'export const virtualMachineHint = { value(): number { return 0; } };',
        'export async function getMachineId(_errorLogger: (error: Error) => void): Promise<string> { return machine; }',
        'export async function getSqmMachineId(_errorLogger: (error: Error) => void): Promise<string> { return sqm; }',
        'export async function getDevDeviceId(_errorLogger: (error: Error) => void): Promise<string> { return device; }'
    ]);
    moduleBody(base+'telemetry/node/telemetryUtils.ts','import { isMacintosh }',[
        "import { getMachineId, getSqmMachineId, getDevDeviceId } from '../../../base/node/id.js';",
        "import type { ILogService } from '../../log/common/log.js';",
        "import type { IStateReadService } from '../../state/node/state.js';",
        ...['MachineId','SqmId','DevDeviceId'].map(id=>
            'export function resolve'+id+'(_state: IStateReadService, log: ILogService): Promise<string> { return get'+
            (id==='SqmId'?'SqmMachineId':id)+'(log.error.bind(log)); }')
    ]);
    moduleBody(base+'telemetry/electron-main/telemetryUtils.ts','import { getDevDeviceId }',[
        "export { resolveMachineId, resolveSqmId, resolveDevDeviceId } from '../node/telemetryUtils.js';"
    ]);
    moduleBody(base+'externalServices/common/serviceMachineId.ts','import { VSBuffer }',[
        "import { generateUuid } from '../../../base/common/uuid.js';",
        "import type { IEnvironmentService } from '../../environment/common/environment.js';",
        "import type { IFileService } from '../../files/common/files.js';",
        "import type { IStorageService } from '../../storage/common/storage.js';",
        'const ephemeralId = generateUuid();',
        'export async function getServiceMachineId(_env: IEnvironmentService, _files: IFileService, _storage: IStorageService | undefined): Promise<string> { return ephemeralId; }'
    ]);
    // Do not generate an argv.json crash identifier or initialize Electron's
    // reporter. Third-party consent cannot turn on product crash uploading.
    replace(main,'app, protocol, crashReporter, Menu','app, protocol, Menu');
    range(main,'// Configure crash reporter\n','// Set logs path before app', '');
    range(main,'function configureCrashReporter(): void {','function getJSFlags(', '');
    replace(app,"import { VSBuffer } from '../../base/common/buffer.js';\n",'');
    replace(app,"import { parse } from '../../base/common/jsonc.js';\n",'');
    replace(app,"import { generateUuid } from '../../base/common/uuid.js';\n",'');
    replace(app,'getPiiPathsFromEnvironment, getTelemetryLevel, getUserContentPathsFromEnvironment',
        'getPiiPathsFromEnvironment, getUserContentPathsFromEnvironment');
    replace(app,'resolveDevDeviceId, validateDevDeviceId','resolveDevDeviceId');
    replace(app,'\n\t\t// Crash reporter\n\t\tthis.updateCrashReporterEnablement();\n','');
    range(app,'\tprivate async updateCrashReporterEnablement()', '\tprivate eventuallyAfterWindowOpen(', '');
    range(app,'\t\t// Validate Device ID is up to date', '\t\tinstantiationService.invokeFunction(accessor => {','');
    moduleBody(workbench+'services/telemetry/common/workbenchTelemetryUtils.ts','import { TelemetryLevel }',[
        "import type { IWorkbenchEnvironmentService } from '../../environment/common/environmentService.js';",
        'export function experimentsEnabled(_configuration: IConfigurationService, _product: IProductService, _environment: IWorkbenchEnvironmentService): boolean { return false; }'
    ]);
    // Strip the transport code in the command line, renderer, debugger
    // and agent processes. Keep the type exports and method signatures used
    // by the upstream services and extension API.
    const ds=base+'telemetry/common/1dsAppender.ts';
    range(ds,'import type { IExtendedConfiguration,','// Interface type which is a subset',[
        "import type { IExtendedTelemetryItem, ITelemetryItem, ITelemetryUnloadState } from '@microsoft/1ds-core-js';",
        "import type { IXHROverride } from '@microsoft/1ds-post-js';",
        "import type { ITelemetryAppender } from './telemetryUtils.js';",'',''
    ].join('\n'));
    range(ds,'const endpointUrl = ','/** Fills in the envelope fields','');
    moduleBody(ds,'async function getClient(',[
        'export abstract class AbstractOneDataSystemAppender implements ITelemetryAppender {',
        '\tconstructor(_internal: boolean, _prefix: string, _defaults: { [key: string]: unknown } | null, _key: string | (() => IAppInsightsCore), _xhr?: IXHROverride) {}',
        '\tlog(_eventName: string, _data?: unknown): void {}',
        '\tasync flush(): Promise<void> {}',
        '}'
    ]);
    moduleBody(base+'telemetry/browser/1dsAppender.ts','import { AbstractOneDataSystemAppender,',[
        "import { AbstractOneDataSystemAppender } from '../common/1dsAppender.js';",
        'export class OneDataSystemWebAppender extends AbstractOneDataSystemAppender {}'
    ]);
    moduleBody(base+'telemetry/node/1dsAppender.ts','import type { IPayloadData,',[
        "import type { IRequestService } from '../../request/common/request.js';",
        "import { AbstractOneDataSystemAppender, type IAppInsightsCore } from '../common/1dsAppender.js';",
        'export class OneDataSystemAppender extends AbstractOneDataSystemAppender {',
        '\tconstructor(_service: IRequestService | undefined, internal: boolean, prefix: string, defaults: { [key: string]: unknown } | null, key: string | (() => IAppInsightsCore)) {',
        '\t\tsuper(internal, prefix, defaults, key);',
        '\t}',
        '}'
    ]);
    const internal=base+'agentHost/node/agentHostMicrosoftTelemetry.ts';
    replace(internal,'Disposable, MutableDisposable, toDisposable','Disposable');
    replace(internal,"import { OneDataSystemAppender } from '../../telemetry/node/1dsAppender.js';\n",'');
    range(internal,'// Public instrumentation key','interface IInternalTelemetryAppender','');
    moduleBody(internal,'function getInternalCommonProperties(',[
        'export class AgentHostInternalTelemetrySender extends Disposable implements IAgentHostInternalTelemetrySink {',
        '\tconstructor(_options: IAgentHostInternalTelemetrySenderOptions = {}) { super(); }',
        '\tsetContext(_context: IAgentHostInternalTelemetryContext | undefined): void {}',
        '\tsend(_name: string, _properties?: TelemetryProps, _measurements?: TelemetryMeasurements): void {}',
        '\tsendForContext(_context: IAgentHostInternalTelemetryContext, _name: string, _properties?: TelemetryProps, _measurements?: TelemetryMeasurements): void {}',
        '}'
    ]);

    // Use real package declarations for type checking, then resolve only
    // first-party telemetry and experiment imports to the local module. Keep
    // other extension-specific plugins intact. No installed VSIX is modified.
    const collectors=read(new URL('./collectors.mjs',import.meta.url),'utf8').replace(/\r\n/g,'\n');
    replace('extensions/esbuild-common.mts','\t\t...(config.additionalOptions || {}),',[
        '\t\t...(config.additionalOptions || {}),',
        "\t\tplugins: [...(config.additionalOptions?.plugins ?? baseOptions.plugins ?? []), {",
        "\t\t\tname: 'oxide-privacy',",
        '\t\t\tsetup(build) {',
        "\t\t\t\tbuild.onResolve({filter: /^(?:@vscode\\/extension-telemetry|vscode-tas-client)$/}, args => ({path: args.path, namespace: 'oxide-privacy'}));",
        "\t\t\t\tbuild.onLoad({filter: /.*/, namespace: 'oxide-privacy'}, () => ({loader:'js',contents:"+JSON.stringify(collectors)+"}));",
        '\t\t\t}',
        '\t\t}]'
    ].join('\n'));

    // Gallery search and actual downloads still work. Do not send an
    // installation statistics POST, correlate downloads to prior searches,
    // or decorate the VSIX URL with installation or update information.
    const gallery=base+'extensionManagement/common/extensionGalleryService.ts';
    range(gallery,'\tasync reportStatistic(publisher:', '\tasync download(extension:',
        '\tasync reportStatistic(_publisher: string, _name: string, _version: string, _type: StatisticType): Promise<void> {}\n\n');
    replace(gallery,'location: URI, operation: InstallOperation): Promise<void> {',
        'location: URI, _operation: InstallOperation): Promise<void> {');
    range(gallery,'\t\tconst operationParam = operation === InstallOperation.Install',
        '\t\ttry {\n\t\t\tawait this.fileService.writeFile(location, context.stream);',
        "\t\tconst context = await this.getAsset(extension.identifier.id, extension.assets.download, AssetType.VSIX, extension.version, 'extensionGalleryService.download');\n\n");
    // A separate extension process must not retain the current user's
    // machine ID. Respect DNT-aware SDKs without changing the environment
    // of unrelated applications or shells.
    replace(workbench+'services/extensions/electron-browser/localProcessExtensionHost.ts',
        'const env = objects.mixin(processEnv, {',[
            'const env = objects.mixin(processEnv, {',
            "\t\t\tDO_NOT_TRACK: '1', NO_TELEMETRY: '1', VSCODE_TELEMETRY_LEVEL: 'off',",
            "\t\t\tOTEL_SDK_DISABLED: 'true', DISABLE_TELEMETRY: '1',"
        ].join('\n'));
}
