using System;
using System.ComponentModel;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Net;
using System.Net.Http;
using System.Text.RegularExpressions;
using System.Threading;
using Newtonsoft.Json.Linq;

public static class KunkunReleaseCheck
{
    private const string Repository = "shuimowang/KunKunIME";
    private const int PageSize = 100;
    private const int MaxPages = 5;
    private static readonly HttpClient Api = CreateClient();

    // This exact, checksum-verified Windows package is also on the project's download server.
    private static readonly Package Bundled = new Package(new Version(0, 1, 17),
        "https://111.229.149.25/public/api/resources/download?hash=jfCuwf2kHFPWzWWmUUTzdQ&file=%2F",
        "0e200988e7e388e30f36c4373abca220a08d72d17ec01c2870ffe853b8bcde92", 48035390);

    private sealed class Package
    {
        internal readonly Version Version;
        internal readonly string Url;
        internal readonly string Sha256;
        internal readonly long Size;

        internal Package(Version version, string url, string sha256, long size)
        {
            Version = version;
            Url = url;
            Sha256 = sha256;
            Size = size;
        }
    }

    private static readonly object CacheLock = new object();
    private static Package cached;
    private static long checkAfter;

    // The caller already resolved the registered, selected or downloaded EXE.
    // A missing update must never prevent that program from opening.
    public static string[] FindUpdate(string programPath)
    {
        if (!string.Equals(Path.GetFileName(programPath), "KunKunIME.exe", StringComparison.OrdinalIgnoreCase))
            return null;
        Version local;
        try
        {
            string product = FileVersionInfo.GetVersionInfo(programPath).ProductVersion;
            if (!Version.TryParse(product, out local) || local.Build < 0 || local.Revision > 0)
                return null;
            local = new Version(local.Major, local.Minor, local.Build);
        }
        catch (Exception ex) when (ex is IOException || ex is UnauthorizedAccessException || ex is Win32Exception || ex is ArgumentException)
        {
            return null;
        }

        Package remote = LatestCached();
        return remote != null && remote.Version > local ? Offer(local.ToString(), remote) : null;
    }

    public static string[] FindInstall()
    {
        Package package = LatestCached();
        if (package == null) throw new InvalidDataException("无法核实 Windows 发行包，请稍后重试或选择已有程序。");
        return Offer("", package);
    }

    private static string[] Offer(string currentVersion, Package package)
    {
        return new[] { currentVersion, package.Version.ToString(), package.Url, package.Sha256,
            package.Size.ToString(CultureInfo.InvariantCulture) };
    }

    private static Package LatestCached()
    {
        lock (CacheLock)
        {
            if (checkAfter <= Environment.TickCount64)
            {
                try
                {
                    cached = Latest();
                    checkAfter = Environment.TickCount64 + 60000;
                }
                catch (Exception ex) when (ex is HttpRequestException || ex is IOException || ex is OperationCanceledException)
                {
                    // Previously verified metadata remains usable during an outage.
                    if (cached == null) cached = Bundled;
                    checkAfter = Environment.TickCount64 + 15000;
                }
                catch (Exception ex) when (ex is InvalidDataException || ex is Newtonsoft.Json.JsonException)
                {
                    cached = null;
                    checkAfter = Environment.TickCount64 + 15000;
                }
            }
            return cached;
        }
    }

    private static HttpClient CreateClient()
    {
        var handler = new HttpClientHandler {
            AllowAutoRedirect = false,
            AutomaticDecompression = DecompressionMethods.GZip | DecompressionMethods.Deflate
        };
        var client = new HttpClient(handler) { MaxResponseContentBufferSize = 8L * 1024 * 1024 };
        client.DefaultRequestHeaders.UserAgent.ParseAdd("KunKunIME-Quicker-Updater");
        client.DefaultRequestHeaders.Accept.ParseAdd("application/vnd.github+json");
        return client;
    }

    private static Package Latest()
    {
        using (var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(2.5)))
        {
            return ReadPages(page =>
            {
                string url = "https://api.github.com/repos/" + Repository + "/releases?per_page=" + PageSize + "&page=" + page;
                string body = Api.GetStringAsync(url, timeout.Token).GetAwaiter().GetResult();
                return JArray.Parse(body);
            });
        }
    }

    private static Package ReadPages(Func<int, JArray> readPage)
    {
        Version best = null;
        JObject selected = null;
        for (int page = 1; page <= MaxPages; page++)
        {
            JArray releases = readPage(page);
            foreach (var release in releases.Children<JObject>())
            {
                if (!JToken.DeepEquals(release["draft"], new JValue(false))
                    || !JToken.DeepEquals(release["prerelease"], new JValue(false))) continue;
                string tag = StringField(release, "tag_name");
                Version candidate;
                if (tag != null && tag.StartsWith("v", StringComparison.Ordinal)
                    && Version.TryParse(tag.Substring(1), out candidate) && candidate.Build >= 0
                    && candidate.Revision < 0 && tag == "v" + candidate.ToString()
                    && (best == null || candidate > best))
                {
                    selected = release;
                    best = candidate;
                }
            }
            if (releases.Count < PageSize)
                return ParsePackage(selected, best);
        }
        throw new InvalidDataException("Windows 发行列表不完整。");
    }

    private static string StringField(JObject record, string key)
    {
        var value = record[key] as JValue;
        return value == null ? null : value.Value as string;
    }

    private static Package ParsePackage(JObject release, Version version)
    {
        var assets = release == null ? null : release["assets"] as JArray;
        string name = "KunKunIME-" + version + "-Windows-x64.zip";
        string url = "https://github.com/" + Repository + "/releases/download/v" + version + "/" + name;
        Package package = null;
        if (assets != null)
        {
            foreach (var asset in assets.Children<JObject>())
            {
                if (StringField(asset, "name") != name) continue;
                string hash = StringField(asset, "digest");
                long size;
                if (package != null || StringField(asset, "state") != "uploaded" || StringField(asset, "browser_download_url") != url
                    || asset["size"] == null || asset["size"].Type != JTokenType.Integer
                    || !long.TryParse(asset["size"].ToString(), NumberStyles.None, CultureInfo.InvariantCulture, out size) || size <= 0
                    || hash == null || !Regex.IsMatch(hash, @"\Asha256:[0-9a-fA-F]{64}\z"))
                    throw new InvalidDataException("Windows 程序包信息无效。");
                package = new Package(version, url, hash.Substring(7).ToLowerInvariant(), size);
            }
        }
        if (package == null) throw new InvalidDataException("找不到对应 Windows 程序包。");
        if (version == Bundled.Version && package.Sha256 == Bundled.Sha256 && package.Size == Bundled.Size)
            return Bundled;
        return package;
    }
}
