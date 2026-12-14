using System;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Threading;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Documents;
using System.Windows.Markup;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using System.Windows.Shapes;
using Path = System.IO.Path;

internal class SetupWindow
{
    readonly Window window;
    readonly Button primary, cancel, remove;
    readonly CheckBox azure, desktop;
    bool removing, busy, done;

    T Find<T>(string name) { return (T)window.FindName(name); }
    void Text(string name, string value) { Find<TextBlock>(name).Text=value; }

    public SetupWindow(bool uninstall)
    {
        using (var stream = Install.Resource("Setup.xaml")) window = (Window)XamlReader.Load(stream);
        var panel = Find<Grid>("Panel");
        double scale=Math.Min(1,Math.Min((SystemParameters.WorkArea.Width-28)/770,(SystemParameters.WorkArea.Height-60)/504));
        panel.LayoutTransform = new ScaleTransform(scale,scale);
        using (var stream = Install.Resource("wt.ico")) {
            var icons = new IconBitmapDecoder(stream,BitmapCreateOptions.PreservePixelFormat,BitmapCacheOption.OnLoad);
            window.Icon = icons.Frames[4];
            Find<Image>("ProductIcon").Source=icons.Frames.OrderByDescending(frame=>frame.PixelWidth).First();
        }
        var waves=Find<Canvas>("Waves");
        var ink=new LinearGradientBrush(Color.FromRgb(97,167,255),Color.FromRgb(246,117,202),0);
        for(int i=0;i<44;i++) {
            var wave=new Polyline {Stroke=ink,StrokeThickness=0.95,Opacity=0.29+0.23*Math.Sin(i*0.12)};
            for(int x=-2;x<=252;x+=2) {
                double y=220+i*2.6+60*Math.Sin(0.017*x+i*.053)+0.16*(125-x);
                wave.Points.Add(new Point(x,y));
            }
            waves.Children.Add(wave);
        }
        primary=Find<Button>("Primary");
        cancel=Find<Button>("Cancel");
        remove=Find<Button>("Remove");
        desktop=Find<CheckBox>("Desktop");
        azure=Find<CheckBox>("Azure");
        bool installed=Install.Installed;
        Text("Version","Version "+Install.Version+"   /   Windows x64");
        Text("Location",Install.Root);
        Find<TextBlock>("Location").ToolTip=Install.Root;
        if (installed) {
            Text("Heading","Manage wt-rs");
            Text("Intro","Update without stopping your shells. Compatible windows switch automatically. Older windows use the new version on next launch.");
            primary.Content="Apply changes";
            remove.Visibility=Visibility.Visible;
            azure.IsChecked=File.Exists(Install.Azure);
            desktop.IsChecked=File.Exists(Install.Link(Environment.SpecialFolder.DesktopDirectory));
        }
        Find<Hyperlink>("Terms").Click+=delegate {
            string text="";
            foreach(string name in new[]{"COMMERCIAL-LICENSE.md","LICENSE"}) {
                using(var reader=new StreamReader(Install.Resource(name))) text+=reader.ReadToEnd()+"\r\n\r\n";
            }
            new Window {Owner=window,Title="wt-rs licences",WindowStartupLocation=WindowStartupLocation.CenterOwner,
                Width=610,Height=460,Content=new TextBox {Text=text,IsReadOnly=true,TextWrapping=TextWrapping.Wrap,
                Padding=new Thickness(25),VerticalScrollBarVisibility=ScrollBarVisibility.Auto,FontSize=14}}.ShowDialog();
        };
        window.Closing+=delegate(object sender,System.ComponentModel.CancelEventArgs e){e.Cancel=busy;};
        cancel.Click+=delegate{window.Close();};
        remove.Click+=delegate{ConfirmRemoval();};
        primary.Click+=delegate{
            if (!done) { Begin(); return; }
            if (!removing) {
                try {Process.Start(new ProcessStartInfo(Install.Terminal){WorkingDirectory=Environment.GetFolderPath(Environment.SpecialFolder.UserProfile)});}
                catch(Exception e){MessageBox.Show(window,e.Message,"Open wt-rs");}
            }
            window.Close();
        };
        if(uninstall) ConfirmRemoval();
    }
    void Status(string heading,string intro,string message)
    {
        Text("Heading",heading);Text("Intro",intro);Text("Message",message);
        Find<StackPanel>("Options").Visibility=Visibility.Collapsed;
        Find<StackPanel>("Status").Visibility=Visibility.Visible;
        Find<ProgressBar>("Progress").Visibility=busy ? Visibility.Visible : Visibility.Collapsed;
        remove.Visibility=Visibility.Collapsed;
        cancel.IsEnabled=primary.IsEnabled=!busy;
    }
    void ConfirmRemoval()
    {
        removing=true;
        primary.Content="Uninstall";
        primary.IsDefault=false;
        Status("Uninstall wt-rs?","Remove wt-rs and its shortcuts from this account.",
            "Your settings and saved layouts will be kept. Close all wt-rs windows before continuing.");
    }
    void Begin()
    {
        if(busy) return;
        busy=true;
        bool cloud=azure.IsChecked==true, shortcut=desktop.IsChecked==true;
        Status(removing?"Removing wt-rs":"Setting up wt-rs","Please keep this window open.",Install.Root);
        var worker = new Thread(delegate(){
            Exception error=null;
            try {Install.Apply(removing,cloud,shortcut);} catch(Exception e){error=e;}
            window.Dispatcher.BeginInvoke(new Action(delegate{
                busy=false;
                if(error!=null) {
                    Status("Setup needs attention","Resolve the problem below and try again.",error.Message);
                    primary.Content="Try again";
                    return;
                }
                done=true;
                Status(removing?"wt-rs removed":"wt-rs is ready",removing?"Your settings are still available.":"Open wt-rs from your Start menu.",
                    removing?"You can close setup now.":cloud?"Select Azure Cloud Shell from the new-tab menu or run azure in a new shell. First use installs Microsoft Azure CLI if needed and prompts you to sign in.":"Press Ctrl+Shift+P to open the command palette or Alt+Shift+D to split a pane.");
                primary.Content=removing?"Close":"Launch wt-rs";
                cancel.Content="Finish";
                if(removing) cancel.Visibility=Visibility.Collapsed;
            }));
        });
        worker.SetApartmentState(ApartmentState.STA);
        worker.Start();
    }
    void Preview(string file)
    {
        Text("Location", @"%LOCALAPPDATA%\Programs\wt-rs");
        var panel=Find<Grid>("Panel");
        var size=new Size(770,504);
        panel.Measure(size);panel.Arrange(new Rect(size));panel.UpdateLayout();
        var bitmap=new RenderTargetBitmap(770,504,96,96,PixelFormats.Pbgra32);
        panel.Background=window.Background;
        panel.UpdateLayout();
        bitmap.Render(panel);
        var encoder=new PngBitmapEncoder();
        encoder.Frames.Add(BitmapFrame.Create(bitmap));
        using(var output=File.Create(file))encoder.Save(output);
    }

    [STAThread]
    static int Main(string[] args)
    {
        bool update=Array.IndexOf(args,"--update")>=0;
        bool quiet=update || Array.IndexOf(args,"--quiet")>=0;
        bool uninstall=Array.IndexOf(args,"--uninstall")>=0;
        bool preview=args.Length==2 && args[0]=="--preview";
        try {
            // Windows locks running executable images. Do maintenance from a
            // private temporary copy so the installed copy can be replaced.
            if(String.Equals(Install.App.Location,Install.Setup,StringComparison.OrdinalIgnoreCase)){
                string temp=Path.Combine(Path.GetTempPath(),"wt-setup-"+Guid.NewGuid().ToString("N")+".exe");
                File.Copy(Install.Setup,temp);
                Process.Start(temp,(uninstall?"--uninstall ":"")+(quiet?"--quiet ":"")+
                    (Array.IndexOf(args,"--azure")>=0?"--azure ":"")+(Array.IndexOf(args,"--desktop")>=0?"--desktop ":"")+"--maintenance");
                return 0;
            }
            using(var gate=new Mutex(false,@"Local\PhoenixxLabs.wt-rs.Setup")) {
                if(!gate.WaitOne(0))throw new IOException("Another instance of wt-rs setup is already running.");
                try {
                    if(update) {
                        if(!Install.Installed || uninstall) throw new IOException("Update requires an existing installation.");
                        Install.Apply(false,File.Exists(Install.Azure),File.Exists(Install.Link(Environment.SpecialFolder.DesktopDirectory)));
                    }
                    else if(quiet) Install.Apply(uninstall,Array.IndexOf(args,"--azure")>=0,Array.IndexOf(args,"--desktop")>=0);
                    else {
                        var ui=new SetupWindow(uninstall);
                        if(preview)ui.Preview(args[1]);else ui.window.ShowDialog();
                    }
                } finally {gate.ReleaseMutex();}
            }
            return 0;
        } catch(Exception e) {
            if(quiet || preview) Console.Error.WriteLine(e);
            else MessageBox.Show(e.Message,"wt-rs Setup",MessageBoxButton.OK,MessageBoxImage.Error);
            return 1;
        }
    }
}
