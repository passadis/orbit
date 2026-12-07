// Orbit server resources:
//   Container Apps (HTTPS ingress, managed certificate; Consumption plan, no VNet)
//   Azure Files share mounted at /data (users.json + repositories)
//   Key Vault for the bootstrap invite, ACR for the image, Log Analytics.
// Identity-based access is RBAC on one user-assigned identity: no registry
// admin user, no Key Vault access policies.

param location string
param tags object
@minLength(13)
param resourceToken string
param adminEmail string
@secure()
param bootstrapInvite string
param serverImageName string
param allowedCidrs array
param oidcIssuer string
param oidcClientId string
param shareQuotaGiB int

var appName = 'orbit-${resourceToken}'
var shareName = 'orbit-data'
// Placeholder until `azd deploy` pushes the real image; it listens on 8080 too,
// so ingress and probes are the same before and after the first deploy.
var placeholderImage = 'mcr.microsoft.com/dotnet/samples:aspnetapp'
var usePlaceholder = empty(serverImageName)

var acrPullRole = '7f951dda-4ed3-4680-a7ca-43fe172d538d'
var kvSecretsUserRole = '4633458b-17de-408a-b874-0445c86b69e6'

resource identity 'Microsoft.ManagedIdentity/userAssignedIdentities@2023-01-31' = {
  name: 'id-${resourceToken}'
  location: location
  tags: tags
}

resource logs 'Microsoft.OperationalInsights/workspaces@2023-09-01' = {
  name: 'log-${resourceToken}'
  location: location
  tags: tags
  properties: {
    sku: { name: 'PerGB2018' }
    retentionInDays: 30
  }
}

resource registry 'Microsoft.ContainerRegistry/registries@2023-07-01' = {
  name: 'cr${resourceToken}'
  location: location
  tags: tags
  sku: { name: 'Basic' }
  properties: { adminUserEnabled: false }
}

resource acrPull 'Microsoft.Authorization/roleAssignments@2022-04-01' = {
  scope: registry
  name: guid(registry.id, identity.id, acrPullRole)
  properties: {
    principalId: identity.properties.principalId
    principalType: 'ServicePrincipal'
    roleDefinitionId: subscriptionResourceId('Microsoft.Authorization/roleDefinitions', acrPullRole)
  }
}

resource vault 'Microsoft.KeyVault/vaults@2023-07-01' = {
  name: 'kv-${resourceToken}'
  location: location
  tags: tags
  properties: {
    tenantId: tenant().tenantId
    sku: { family: 'A', name: 'standard' }
    enableRbacAuthorization: true
    enableSoftDelete: true
    softDeleteRetentionInDays: 7
  }
}

resource inviteSecret 'Microsoft.KeyVault/vaults/secrets@2023-07-01' = {
  parent: vault
  name: 'orbit-bootstrap-invite'
  properties: { value: bootstrapInvite }
}

resource kvSecretsUser 'Microsoft.Authorization/roleAssignments@2022-04-01' = {
  scope: vault
  name: guid(vault.id, identity.id, kvSecretsUserRole)
  properties: {
    principalId: identity.properties.principalId
    principalType: 'ServicePrincipal'
    roleDefinitionId: subscriptionResourceId('Microsoft.Authorization/roleDefinitions', kvSecretsUserRole)
  }
}

resource storage 'Microsoft.Storage/storageAccounts@2023-05-01' = {
  name: 'st${resourceToken}'
  location: location
  tags: tags
  sku: { name: 'Standard_LRS' }
  kind: 'StorageV2'
  properties: {
    minimumTlsVersion: 'TLS1_2'
    supportsHttpsTrafficOnly: true
    allowBlobPublicAccess: false
    // Container Apps mounts SMB shares with the account key.
    allowSharedKeyAccess: true
  }
}

resource fileService 'Microsoft.Storage/storageAccounts/fileServices@2023-05-01' = {
  parent: storage
  name: 'default'
  properties: {
    shareDeleteRetentionPolicy: { enabled: true, days: 7 }
  }
}

resource share 'Microsoft.Storage/storageAccounts/fileServices/shares@2023-05-01' = {
  parent: fileService
  name: shareName
  properties: { shareQuota: shareQuotaGiB }
}

resource env 'Microsoft.App/managedEnvironments@2024-03-01' = {
  name: 'cae-${resourceToken}'
  location: location
  tags: tags
  properties: {
    workloadProfiles: [
      { name: 'Consumption', workloadProfileType: 'Consumption' }
    ]
    appLogsConfiguration: {
      destination: 'log-analytics'
      logAnalyticsConfiguration: {
        customerId: logs.properties.customerId
        sharedKey: logs.listKeys().primarySharedKey
      }
    }
  }
}

resource envStorage 'Microsoft.App/managedEnvironments/storages@2024-03-01' = {
  parent: env
  name: shareName
  properties: {
    azureFile: {
      accountName: storage.name
      accountKey: storage.listKeys().keys[0].value
      shareName: shareName
      accessMode: 'ReadWrite'
    }
  }
  dependsOn: [share]
}

var restrictions = [for (cidr, i) in allowedCidrs: {
  name: 'allow-${i}'
  ipAddressRange: cidr
  action: 'Allow'
}]

var baseEnv = [
  { name: 'ORB_LISTEN', value: '0.0.0.0:8080' }
  { name: 'ORB_DATA_DIR', value: '/data' }
  // The ingress terminates TLS with a managed certificate. Requests stay
  // signed end to end, so the proxy cannot alter or replay them.
  { name: 'ORB_TLS', value: 'off' }
  { name: 'ORB_TRUST_PROXY', value: 'true' }
  { name: 'ORB_BOOTSTRAP_ADMIN', value: adminEmail }
  { name: 'ORB_BOOTSTRAP_INVITE', secretRef: 'bootstrap-invite' }
]
var oidcEnv = empty(oidcIssuer) || empty(oidcClientId) ? [] : [
  { name: 'ORB_OIDC_ISSUER', value: oidcIssuer }
  { name: 'ORB_OIDC_CLIENT_ID', value: oidcClientId }
]

resource app 'Microsoft.App/containerApps@2024-03-01' = {
  name: appName
  location: location
  tags: union(tags, { 'azd-service-name': 'server' })
  identity: {
    type: 'UserAssigned'
    userAssignedIdentities: { '${identity.id}': {} }
  }
  properties: {
    environmentId: env.id
    workloadProfileName: 'Consumption'
    configuration: {
      activeRevisionsMode: 'Single'
      ingress: {
        external: true
        targetPort: 8080
        transport: 'auto'
        allowInsecure: false
        ipSecurityRestrictions: empty(allowedCidrs) ? null : restrictions
      }
      registries: [
        { server: registry.properties.loginServer, identity: identity.id }
      ]
      secrets: [
        {
          name: 'bootstrap-invite'
          keyVaultUrl: inviteSecret.properties.secretUri
          identity: identity.id
        }
      ]
    }
    template: {
      containers: [
        {
          name: 'server'
          image: usePlaceholder ? placeholderImage : serverImageName
          resources: { cpu: json('0.5'), memory: '1Gi' }
          env: concat(baseEnv, oidcEnv)
          volumeMounts: [
            { volumeName: 'data', mountPath: '/data' }
          ]
          // TCP probes work for both the placeholder and the server.
          probes: [
            { type: 'Liveness', tcpSocket: { port: 8080 }, periodSeconds: 30 }
            { type: 'Readiness', tcpSocket: { port: 8080 }, periodSeconds: 10 }
          ]
        }
      ]
      // The user store and per-repository ref locks are single-writer.
      scale: { minReplicas: 1, maxReplicas: 1 }
      volumes: [
        {
          name: 'data'
          storageType: 'AzureFile'
          storageName: envStorage.name
          // Owned by the image's non-root user (65532) and private to it.
          mountOptions: 'uid=65532,gid=65532,dir_mode=0700,file_mode=0600,nobrl,mfsymlinks,cache=strict'
        }
      ]
    }
  }
  dependsOn: [acrPull, kvSecretsUser]
}

output registryEndpoint string = registry.properties.loginServer
output environmentName string = env.name
output keyVaultName string = vault.name
output storageAccount string = storage.name
output shareName string = shareName
output appName string = app.name
output fqdn string = app.properties.configuration.ingress.fqdn
