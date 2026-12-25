using System;
using System.Diagnostics;
using System.Drawing;
using System.IO;
using System.Net;
using System.Threading;
using System.Windows.Forms;

static class GatewayTray
{
    const string Title = "OpenAI 本地网关";
    static int Port = 18341;
    static string Address { get { return "http://127.0.0.1:" + Port; } }
    static string StopEvent { get { return @"Local\OpenAILocalGateway_" + Port + "_Stop"; } }

    static void LoadPort()
    {
        var config = File.ReadAllText(Path.Combine(AppDomain.CurrentDomain.BaseDirectory, "gateway.json"));
        var json = new System.Web.Script.Serialization.JavaScriptSerializer();
        var data = json.Deserialize<System.Collections.Generic.Dictionary<string, object>>(config);
        object value;
        if (data.TryGetValue("port", out value))
        {
            if (!(value is int) || (int)value < 1024 || (int)value > 65535)
                throw new FormatException("port 必须是 1024 至 65535 的整数。");
            Port = (int)value;
        }
    }

    static bool Healthy()
    {
        try
        {
            var request = (HttpWebRequest)WebRequest.Create(Address + "/health");
            request.Proxy = null;
            request.AllowAutoRedirect = false;
            request.Timeout = request.ReadWriteTimeout = 600;
            using (var response = request.GetResponse())
            using (var reader = new StreamReader(response.GetResponseStream()))
                return reader.ReadToEnd().Contains("\"service\":\"OpenAILocalGateway\"");
        }
        catch (WebException) { return false; }
        catch (IOException) { return false; }
    }

    // 使用短时提示窗，不依赖 Windows 通知开关，也不抢占输入焦点。
    sealed class Notice : Form
    {
        protected override bool ShowWithoutActivation { get { return true; } }
        readonly System.Windows.Forms.Timer timer = new System.Windows.Forms.Timer();
        public Notice(string state, string detail, bool running)
        {
            Text = Title + " · " + state;
            FormBorderStyle = FormBorderStyle.None;
            ShowInTaskbar = false;
            StartPosition = FormStartPosition.Manual;
            TopMost = true;
            BackColor = Color.FromArgb(25, 37, 54);
            ClientSize = new Size(342, 90);
            var area = Screen.FromPoint(Cursor.Position).WorkingArea;
            Location = new Point(area.Right - Width - 18, area.Bottom - Height - 18);
            var accent = running ? Color.FromArgb(92, 226, 181) : Color.LightSkyBlue;
            Controls.Add(new Panel { Dock = DockStyle.Left, Width = 5, BackColor = accent });
            Controls.Add(new Label { Text = Text, Bounds = new Rectangle(20, 15, 316, 28),
                Font = new Font("Microsoft YaHei UI", 16, FontStyle.Bold, GraphicsUnit.Pixel), ForeColor = accent });
            Controls.Add(new Label { Text = detail, Bounds = new Rectangle(20, 50, 316, 28),
                Font = new Font("Microsoft YaHei UI", 14, GraphicsUnit.Pixel), ForeColor = Color.White });
            timer.Interval = 3500;
            timer.Tick += delegate { Close(); };
            Shown += delegate { timer.Start(); };
            FormClosed += delegate { timer.Dispose(); };
        }
    }

    static void ShowStatus(string state, string detail, bool running)
    {
        using (var notice = new Notice(state, detail, running)) Application.Run(notice);
    }

    [STAThread]
    static void Main(string[] args)
    {
        Application.EnableVisualStyles();
        try { LoadPort(); }
        catch (Exception ex) { MessageBox.Show("请检查 gateway.json。\n" + ex.Message, Title); return; }
#if STOP_ONLY
        bool stoppingRequested = true;
#else
        bool stoppingRequested = args.Length == 1 && args[0] == "stop";
#endif
        if (stoppingRequested)
        {
            EventWaitHandle signal;
            if (EventWaitHandle.TryOpenExisting(StopEvent, out signal))
                using (signal) signal.Set();
            else ShowStatus("未运行", "无需重复停止", false);
            return;
        }
        bool owner;
        using (var stop = new EventWaitHandle(false, EventResetMode.ManualReset, StopEvent, out owner))
        {
            if (!owner)
            {
                bool stopping = stop.WaitOne(0);
                stop.Close();
                if (stopping) ShowStatus("正在停止", "请稍后再启动", false);
                else if (Healthy()) ShowStatus("已在运行", Address + "/v1", true);
                else ShowStatus("暂未就绪", "请稍后通过托盘菜单查看网关状态", false);
                return;
            }
            try { Run(stop); }
            catch (Exception ex) { MessageBox.Show(ex.Message, Title, MessageBoxButtons.OK, MessageBoxIcon.Error); return; }
        }
        ShowStatus("已停止", "需要使用时可再次启动网关", false);
    }

    static void CopyAddress(string path)
    {
        try { Clipboard.SetText(Address + path); }
        catch (System.Runtime.InteropServices.ExternalException) {
            MessageBox.Show(Address + path, "剪贴板被占用，请手动复制");
        }
    }

    static void Run(EventWaitHandle stop)
    {
        string home = AppDomain.CurrentDomain.BaseDirectory;
        string node = Path.Combine(home, "runtime", "node.exe");
#if !PORTABLE
        if (!File.Exists(node)) node = null;
        foreach (string dir in Environment.GetEnvironmentVariable("PATH").Split(';'))
        {
            if (node != null) break;
            string candidate = Path.Combine(dir.Trim().Trim('"'), "node.exe");
            if (Path.IsPathRooted(candidate) && File.Exists(candidate)) { node = candidate; break; }
        }
#endif
        if (!File.Exists(node)) throw new FileNotFoundException("未找到 Node.js，请完整解压网关目录并保留 runtime 文件夹。");
        var info = new ProcessStartInfo(node, "\"" + Path.Combine(home, "bridge.mjs") + "\"") {
            WorkingDirectory = home, UseShellExecute = false, CreateNoWindow = true
        };
        using (var menu = new ContextMenuStrip())
        using (var tray = new NotifyIcon())
        using (var timer = new System.Windows.Forms.Timer())
        using (var child = Process.Start(info))
        {
            // 只管理本次启动的子进程，避免误停其他服务。
            try
            {
                string panel = Path.Combine(home, "网关面板.exe");
                if (File.Exists(panel))
                {
                    menu.Items.Add("打开控制面板", null, delegate { Process.Start(panel); });
                    tray.DoubleClick += delegate { Process.Start(panel); };
                    menu.Items.Add(new ToolStripSeparator());
                }
                menu.Items.Add("复制 API 地址（自动）", null, delegate { CopyAddress("/v1"); });
                menu.Items.Add("复制 API 地址（强制转换）", null, delegate { CopyAddress("/convert/v1"); });
                menu.Items.Add("复制 API 地址（直接转发）", null, delegate { CopyAddress("/direct/v1"); });
                menu.Items.Add(new ToolStripSeparator());
                menu.Items.Add("查看网关状态", null, delegate { Process.Start(Address + "/health"); });
                menu.Items.Add("打开配置文件", null, delegate { Process.Start("notepad.exe", "\"" + Path.Combine(home, "gateway.json") + "\""); });
                menu.Items.Add("停止网关（所有客户端）", null, delegate { stop.Set(); });
                tray.Icon = SystemIcons.Application;
                tray.Text = Title + " | " + Address;
                tray.ContextMenuStrip = menu;
                tray.Visible = true;
                var elapsed = Stopwatch.StartNew();
                while (!child.HasExited && !stop.WaitOne(100) && !Healthy())
                {
                    if (elapsed.ElapsedMilliseconds > 8000)
                        throw new Exception("网关未能就绪，请检查本机端口 " + Port + " 和 gateway.json。");
                }
                if (stop.WaitOne(0)) return;
                if (child.HasExited) throw new Exception("网关启动失败，请检查端口 " + Port + " 和 gateway.json。");
                var notice = new Notice("启动成功", Address + "/v1", true);
                notice.Show();
                timer.Interval = 300;
                timer.Tick += delegate {
                    if (stop.WaitOne(0) || child.HasExited) {
                        if (!notice.IsDisposed) notice.Close();
                        Application.ExitThread();
                    }
                };
                timer.Start();
                Application.Run();
                if (child.HasExited && child.ExitCode != 0 && !stop.WaitOne(0))
                    throw new Exception("服务启动失败或已退出，请检查端口 " + Port + " 是否被占用。");
            }
            finally
            {
                tray.Visible = false;
                if (!child.HasExited) {
                    child.Kill();
                    if (!child.WaitForExit(5000)) throw new Exception("网关停止超时，请检查服务状态。");
                }
            }
        }
    }
}
