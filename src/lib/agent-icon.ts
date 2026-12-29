// Which website an Agent credential alias belongs to, for the card's logo.
//
// Aliases are short service names (`github`, `npm`, `openai`). A built-in
// table maps the common ones to their site; an alias that is itself a domain
// (`api.openai.com`) is used directly. Anything else has no logo rather than
// guessing a random `alias.com` that might belong to someone else.

const KNOWN_SITES: Record<string, string> = {
  anthropic: "anthropic.com",
  atlassian: "atlassian.com",
  aws: "aws.amazon.com",
  azure: "azure.microsoft.com",
  baidu: "baidu.com",
  binance: "binance.com",
  bitbucket: "bitbucket.org",
  bing: "bing.com",
  claude: "claude.ai",
  cloudflare: "cloudflare.com",
  cloudinary: "cloudinary.com",
  datadog: "datadoghq.com",
  deepseek: "deepseek.com",
  dingtalk: "dingtalk.com",
  discord: "discord.com",
  docker: "docker.com",
  facebook: "facebook.com",
  feishu: "feishu.cn",
  figma: "figma.com",
  firebase: "firebase.google.com",
  gemini: "gemini.google.com",
  gitee: "gitee.com",
  github: "github.com",
  gitlab: "gitlab.com",
  google: "google.com",
  huggingface: "huggingface.co",
  jira: "atlassian.com",
  lark: "larksuite.com",
  linear: "linear.app",
  mailgun: "mailgun.com",
  microsoft: "microsoft.com",
  mongodb: "mongodb.com",
  mysql: "mysql.com",
  netlify: "netlify.com",
  notion: "notion.so",
  npm: "npmjs.com",
  openai: "openai.com",
  openrouter: "openrouter.ai",
  openweather: "openweathermap.org",
  paypal: "paypal.com",
  postgres: "postgresql.org",
  postgresql: "postgresql.org",
  pypi: "pypi.org",
  redis: "redis.io",
  reddit: "reddit.com",
  sentry: "sentry.io",
  sendgrid: "sendgrid.com",
  siliconflow: "siliconflow.cn",
  slack: "slack.com",
  stripe: "stripe.com",
  supabase: "supabase.com",
  telegram: "telegram.org",
  tencent: "tencent.com",
  twilio: "twilio.com",
  vercel: "vercel.com",
  wechat: "weixin.qq.com",
  wikipedia: "wikipedia.org",
  x: "x.com",
  youtube: "youtube.com",
};

const DOMAIN_RE = /^[a-z0-9-]+(\.[a-z0-9-]+)+$/;

/**
 * The site a credential alias belongs to, as a URL the icon fetcher accepts:
 * a built-in service mapping (also matched against the part before `-`, `_`,
 * `@` or `:` so `github-prod` finds GitHub) or the alias itself when it is a
 * domain. `null` when nothing sensible can be inferred.
 */
export function agentAliasSite(alias: string): string | null {
  const key = alias.trim().toLowerCase();
  if (!key) return null;
  if (DOMAIN_RE.test(key)) return `https://${key}`;
  // Leading ASCII word: "NPM Token" → npm, "Gitee私人令牌" → gitee,
  // "github-prod" → github. An alias that starts with something unknown
  // ("my-internal-token") still finds nothing.
  const lead = /^[a-z0-9]+/.exec(key)?.[0];
  const domain =
    KNOWN_SITES[key] ?? (lead ? KNOWN_SITES[lead] : undefined);
  return domain ? `https://${domain}` : null;
}
