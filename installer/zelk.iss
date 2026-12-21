; Мастер Windows. Вопросы Zelk собираются здесь, настройки записывает Zelk_mcp-setup.exe --apply.

#define MyAppName "Zelk"
#define MyAppVersion "2.0"
#define MyAppExe "Zelk_mcp-setup.exe"

[Setup]
AppId={{8F4E2C1A-9B37-4D6E-A1C5-7E2B90D4F618}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppPublisher=Zelk
DefaultDirName={localappdata}\Zelk
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
OutputDir=..\Сборка
OutputBaseFilename=Zelk_mcp-setup
SetupIconFile=..\zelk.ico
UninstallDisplayIcon={app}\zelk-desktop.exe
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
CloseApplications=force
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible

[Languages]
Name: "russian"; MessagesFile: "compiler:Languages\Russian.isl"

[Types]
Name: "full"; Description: "Полная установка"
Name: "client"; Description: "Только клиент"

[Components]
Name: "full"; Description: "Сервер, база и окно Zelk"; Types: full; Flags: exclusive fixed
Name: "client"; Description: "Только окно Zelk, панель уже работает"; Types: client; Flags: exclusive fixed

[Tasks]
Name: "shortcuts"; Description: "Ярлыки на рабочем столе и в меню Пуск"; GroupDescription: "Дополнительно:"
Name: "autostart"; Description: "Запускать сервер при входе в Windows"; GroupDescription: "Дополнительно:"; Components: full

[Files]
Source: "..\target\release\Zelk_mcp-server.exe"; DestDir: "{app}"; Components: full; Flags: ignoreversion
Source: "..\target\release\Zelk_mcp.exe"; DestDir: "{app}"; Components: full; Flags: ignoreversion
Source: "..\schema.sql"; DestDir: "{app}"; Components: full; Flags: ignoreversion
Source: "..\target\release\Zelk-settings.exe"; DestDir: "{app}"; Components: full; Flags: ignoreversion
Source: "..\target\release\Zelk-service.exe"; DestDir: "{app}"; Components: full; Flags: ignoreversion
Source: "..\apps\desktop\src-tauri\target\release\zelk-desktop.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\target\release\{#MyAppExe}"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autodesktop}\Настройки сервера"; Filename: "{app}\Zelk-settings.exe"; Components: full; Tasks: shortcuts
Name: "{autoprograms}\Настройки сервера"; Filename: "{app}\Zelk-settings.exe"; Components: full; Tasks: shortcuts
Name: "{autodesktop}\Zelk"; Filename: "{app}\zelk-desktop.exe"; Tasks: shortcuts
Name: "{autoprograms}\Zelk"; Filename: "{app}\zelk-desktop.exe"; Tasks: shortcuts
Name: "{userstartup}\Zelk — запуск сервера"; Filename: "{app}\{#MyAppExe}"; Parameters: "--start"; Components: full; Tasks: autostart

[UninstallDelete]
Type: files; Name: "{app}\client.json"
Type: files; Name: "{app}\panel.pid"
Type: files; Name: "{app}\panel.log"

[Code]
var
  LoginPage: TInputQueryWizardPage;
  RolesPage: TInputQueryWizardPage;
  MemoPage: TWizardPage;
  MemoEdit: TNewEdit;
  MemoBrowse: TNewButton;
  AudiencePage: TInputOptionWizardPage;
  BindPage: TInputQueryWizardPage;
  DatabasePage: TInputOptionWizardPage;
  DockerPage: TInputQueryWizardPage;
  NativePage: TInputQueryWizardPage;
  VersionPage: TInputQueryWizardPage;
  VolumePage: TInputOptionWizardPage;
  TlsPage: TInputFileWizardPage;
  RootPage: TInputFileWizardPage;
  AddressPage: TInputQueryWizardPage;

function RandomPass: String;
var
  I: Integer;
  Chars: String;
begin
  Chars := 'abcdefghijklmnopqrstuvwxyz0123456789';
  Result := '';
  for I := 1 to 20 do
    Result := Result + Chars[Random(Length(Chars)) + 1];
end;

function IsLoopback(const S: String): Boolean;
var
  T: String;
begin
  T := LowerCase(Trim(S));
  Result := (T = '') or (T = '127.0.0.1') or (T = 'localhost') or (T = '::1');
end;

function IdentOk(const S: String): Boolean;
var
  I: Integer;
  C: Char;
  T: String;
begin
  T := LowerCase(Trim(S));
  Result := (Length(T) >= 1) and (Length(T) <= 63);
  if not Result then Exit;
  C := T[1];
  Result := ((C >= 'a') and (C <= 'z')) or (C = '_');
  if not Result then Exit;
  for I := 1 to Length(T) do
  begin
    C := T[I];
    if not ((((C >= 'a') and (C <= 'z')) or ((C >= '0') and (C <= '9')) or (C = '_'))) then
      Result := False;
  end;
end;

function PortOk(const S: String): Boolean;
var
  N: Integer;
begin
  N := StrToIntDef(Trim(S), 0);
  Result := (N >= 1) and (N <= 65535);
end;

procedure KillImage(const Image: String);
var
  Code: Integer;
begin
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /T /IM ' + Image, '', SW_HIDE, ewWaitUntilTerminated, Code);
end;

procedure StopZelkApps;
begin
  KillImage('zelk-desktop.exe');
  KillImage('Zelk-settings.exe');
  KillImage('Zelk_mcp-server.exe');
  KillImage('Zelk_mcp.exe');
  KillImage('Zelk-service.exe');
  KillImage('migrate.exe');
  Sleep(400);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  StopZelkApps;
  Result := '';
end;

function InitializeUninstall(): Boolean;
begin
  StopZelkApps;
  Result := True;
end;

function EnvValue(const Path, Key: String): String;
var
  Lines: TArrayOfString;
  I, P: Integer;
  Line, Name: String;
begin
  Result := '';
  if not LoadStringsFromFile(Path, Lines) then
    Exit;
  for I := 0 to GetArrayLength(Lines) - 1 do
  begin
    Line := Trim(Lines[I]);
    P := Pos('=', Line);
    if P > 0 then
    begin
      Name := Trim(Copy(Line, 1, P - 1));
      if Name = Key then
      begin
        Result := Trim(Copy(Line, P + 1, Length(Line)));
        Exit;
      end;
    end;
  end;
end;

procedure PrefillDockerAdmin;
var
  User: String;
begin
  User := EnvValue(ExpandConstant('{app}\.env'), 'POSTGRES_USER');
  if User <> '' then
    DockerPage.Values[2] := User;
end;

function TomlValue(const Path, Section, Key: String): String;
var
  Lines: TArrayOfString;
  I, P: Integer;
  Line, Current: String;
begin
  Result := '';
  Current := '';
  if not LoadStringsFromFile(Path, Lines) then
    Exit;
  for I := 0 to GetArrayLength(Lines) - 1 do
  begin
    Line := Trim(Lines[I]);
    if (Length(Line) > 1) and (Line[1] = '[') then
      Current := Copy(Line, 2, Length(Line) - 2)
    else if Current = Section then
    begin
      P := Pos('=', Line);
      if (P > 0) and (Trim(Copy(Line, 1, P - 1)) = Key) then
      begin
        Result := Trim(Copy(Line, P + 1, Length(Line)));
        Exit;
      end;
    end;
  end;
end;

procedure PrefillPort(Page: TInputQueryWizardPage; Index: Integer; const Path, Section: String);
var
  Port: String;
begin
  Port := TomlValue(Path, Section, 'port');
  if StrToIntDef(Port, 0) > 0 then
    Page.Values[Index] := Port;
end;

{ Переустановка: порты прежней установки, чтобы база и клиенты остались на старых адресах. }
procedure PrefillPorts;
var
  Path: String;
begin
  Path := AddBackslash(WizardDirValue) + 'config.toml';
  if not FileExists(Path) then
    Exit;
  PrefillPort(DockerPage, 0, Path, 'database.docker');
  PrefillPort(NativePage, 3, Path, 'database.native');
  PrefillPort(BindPage, 1, Path, 'server');
  PrefillPort(BindPage, 2, Path, 'mcp');
end;

procedure CurPageChanged(CurPageID: Integer);
begin
  if CurPageID = DockerPage.ID then
    PrefillDockerAdmin;
end;

function SecretOk(const S: String): Boolean;
var
  I: Integer;
begin
  Result := (Length(S) >= 8) and (Length(S) <= 128);
  if not Result then Exit;
  for I := 1 to Length(S) do
    if S[I] <= ' ' then
      Result := False;
end;

procedure MemoBrowseClick(Sender: TObject);
var
  Dir: String;
begin
  Dir := MemoEdit.Text;
  if BrowseForFolder('Папка для файла с паролями', Dir, True) then
    MemoEdit.Text := Dir;
end;

procedure InitializeWizard;
var
  MemoHint: TNewStaticText;
begin
  LoginPage := CreateInputQueryPage(wpSelectComponents,
    'Первый администратор', 'Этим логином открываются окно Zelk и настройки.',
    'Пароль короче 8 символов не принимается. Общего пароля панели больше нет.');
  LoginPage.Add('Логин:', False);
  LoginPage.Add('Пароль:', True);
  LoginPage.Values[0] := 'admin';

  RolesPage := CreateInputQueryPage(LoginPage.ID,
    'Имена записи и чтения', 'Имена уже подставлены.',
    'Пароли можно оставить предложенные или вписать свои.');
  RolesPage.Add('Имя записи:', False);
  RolesPage.Add('Пароль записи:', True);
  RolesPage.Add('Имя чтения:', False);
  RolesPage.Add('Пароль чтения:', True);
  RolesPage.Values[0] := 'graph_writer';
  RolesPage.Values[1] := RandomPass;
  RolesPage.Values[2] := 'graph_reader';
  RolesPage.Values[3] := RandomPass;

  MemoPage := CreateCustomPage(RolesPage.ID,
    'Памятка с паролями', 'Файл — открытый текст. Его не кладут в общую папку.');
  MemoHint := TNewStaticText.Create(MemoPage);
  MemoHint.Parent := MemoPage.Surface;
  MemoHint.Caption := 'Папка для Zelk-пароли.txt. Пустое поле — файл пишется в папку установки.';
  MemoHint.AutoSize := False;
  MemoHint.WordWrap := True;
  MemoHint.Left := 0;
  MemoHint.Top := 0;
  MemoHint.Width := MemoPage.SurfaceWidth;
  MemoHint.Height := ScaleY(32);
  MemoEdit := TNewEdit.Create(MemoPage);
  MemoEdit.Parent := MemoPage.Surface;
  MemoEdit.Left := 0;
  MemoEdit.Top := MemoHint.Top + MemoHint.Height + ScaleY(8);
  MemoEdit.Width := MemoPage.SurfaceWidth - ScaleX(90);
  MemoEdit.Text := '';
  MemoBrowse := TNewButton.Create(MemoPage);
  MemoBrowse.Parent := MemoPage.Surface;
  MemoBrowse.Caption := 'Обзор...';
  MemoBrowse.Left := MemoEdit.Left + MemoEdit.Width + ScaleX(8);
  MemoBrowse.Top := MemoEdit.Top - ScaleY(1);
  MemoBrowse.Width := ScaleX(80);
  MemoBrowse.Height := ScaleY(23);
  MemoBrowse.OnClick := @MemoBrowseClick;

  AudiencePage := CreateInputOptionPage(MemoPage.ID,
    'Кто подключается', 'На этой машине сервер слушает только этот компьютер.',
    'Для других компьютеров нужен адрес в сети и сертификат.', True, False);
  AudiencePage.Add('На этой машине');
  AudiencePage.Add('Сервер для других компьютеров');
  AudiencePage.SelectedValueIndex := 0;

  BindPage := CreateInputQueryPage(AudiencePage.ID,
    'Адрес сервера', 'Адрес, на котором сервер будет слушать.', '');
  BindPage.Add('Адрес:', False);
  BindPage.Add('Порт панели:', False);
  BindPage.Add('Порт MCP:', False);
  BindPage.Values[0] := '0.0.0.0';
  BindPage.Values[1] := '8765';
  BindPage.Values[2] := '9020';

  DatabasePage := CreateInputOptionPage(BindPage.ID,
    'Где хранить граф', 'Контейнер поднимается сам.',
    'Уже установленный PostgreSQL спрашивает свой адрес и пароль администратора.', True, False);
  DatabasePage.Add('Контейнер на этом компьютере');
  DatabasePage.Add('Уже установленный PostgreSQL');
  DatabasePage.SelectedValueIndex := 0;

  DockerPage := CreateInputQueryPage(DatabasePage.ID,
    'Контейнер', 'Адрес базы будет 127.0.0.1.',
    'Имя администратора можно сменить. Пустой пароль — создать случайный. При переустановке прежние имя и пароль сохраняются, если том уже есть.');
  DockerPage.Add('Порт базы:', False);
  DockerPage.Add('Имя базы:', False);
  DockerPage.Add('Пользователь-администратор:', False);
  DockerPage.Add('Пароль администратора:', True);
  DockerPage.Values[0] := '5433';
  DockerPage.Values[1] := 'code_graph';
  DockerPage.Values[2] := 'postgres';

  NativePage := CreateInputQueryPage(DockerPage.ID,
    'PostgreSQL', 'Пароль уже установленного сервера.', '');
  NativePage.Add('Адрес:', False);
  NativePage.Add('Пользователь-администратор:', False);
  NativePage.Add('Пароль администратора:', True);
  NativePage.Add('Порт базы:', False);
  NativePage.Add('Имя базы:', False);
  NativePage.Values[0] := '127.0.0.1';
  NativePage.Values[1] := 'postgres';
  NativePage.Values[3] := '5432';
  NativePage.Values[4] := 'code_graph';

  VersionPage := CreateInputQueryPage(NativePage.ID,
    'Версия PostgreSQL', 'Список: 16, 17, 18, 19. По умолчанию 18.',
    'Свой тег нужен только для нестандартного образа. Версия выше 18 пока не проверена Zelk.');
  VersionPage.Add('Версия:', False);
  VersionPage.Add('Свой тег образа:', False);
  VersionPage.Values[0] := '18';

  VolumePage := CreateInputOptionPage(VersionPage.ID,
    'Существующий том базы', 'Если том уже есть, установщик проверит пароль.',
    'При отказе выберите действие. Сброс через docker exec сохраняет данные. Стирание тома удаляет данные.', True, False);
  VolumePage.Add('Продолжить с известным паролем');
  VolumePage.Add('Ввести пароль вручную');
  VolumePage.Add('Сбросить пароль через docker exec');
  VolumePage.Add('Стереть том');
  VolumePage.SelectedValueIndex := 0;

  TlsPage := CreateInputFilePage(VolumePage.ID,
    'Сертификат', 'Без сертификата сервер для других компьютеров не запустится.', '');
  TlsPage.Add('Сертификат:', 'Сертификаты|*.crt;*.pem|Все файлы|*.*', '.crt');
  TlsPage.Add('Ключ:', 'Ключи|*.key;*.pem|Все файлы|*.*', '.key');

  RootPage := CreateInputFilePage(TlsPage.ID,
    'Корневой сертификат PostgreSQL', 'Он нужен, когда база не на этом компьютере.', '');
  RootPage.Add('Корневой сертификат:', 'Сертификаты|*.crt;*.pem|Все файлы|*.*', '.crt');

  AddressPage := CreateInputQueryPage(RootPage.ID,
    'Адрес панели', 'Панель, которая уже запущена.', 'Например http://127.0.0.1:8765');
  AddressPage.Add('Адрес панели:', False);
  AddressPage.Values[0] := 'http://127.0.0.1:8765';
end;

function FullSelected: Boolean;
begin
  Result := WizardIsComponentSelected('full');
end;

function ShouldSkipPage(PageID: Integer): Boolean;
begin
  Result := False;
  if (PageID = LoginPage.ID) or (PageID = RolesPage.ID) or (PageID = MemoPage.ID)
    or (PageID = AudiencePage.ID) or (PageID = DatabasePage.ID) then
    Result := not FullSelected
  else if PageID = BindPage.ID then
    Result := (not FullSelected) or (AudiencePage.SelectedValueIndex = 0)
  else if PageID = DockerPage.ID then
    Result := (not FullSelected) or (DatabasePage.SelectedValueIndex = 1)
  else if PageID = NativePage.ID then
    Result := (not FullSelected) or (DatabasePage.SelectedValueIndex = 0)
  else if PageID = VersionPage.ID then
    Result := (not FullSelected) or (DatabasePage.SelectedValueIndex = 1)
  else if PageID = VolumePage.ID then
    Result := (not FullSelected) or (DatabasePage.SelectedValueIndex = 1)
  else if PageID = TlsPage.ID then
    Result := (not FullSelected) or (AudiencePage.SelectedValueIndex = 0) or IsLoopback(BindPage.Values[0])
  else if PageID = RootPage.ID then
    Result := (not FullSelected) or (DatabasePage.SelectedValueIndex = 0) or IsLoopback(NativePage.Values[0])
  else if PageID = AddressPage.ID then
    Result := FullSelected;
end;

function NextButtonClick(CurPageID: Integer): Boolean;
var
  Url, UiPort, McpPort: String;
begin
  Result := True;
  if CurPageID = wpSelectDir then
    PrefillPorts;
  if CurPageID = LoginPage.ID then
  begin
    if (Trim(LoginPage.Values[0]) = '') or (not SecretOk(LoginPage.Values[1])) then
    begin
      MsgBox('Укажите логин и пароль администратора не короче 8 символов, без пробела.', mbError, MB_OK);
      Result := False;
    end;
  end
  else if CurPageID = RolesPage.ID then
  begin
    RolesPage.Values[0] := LowerCase(Trim(RolesPage.Values[0]));
    RolesPage.Values[2] := LowerCase(Trim(RolesPage.Values[2]));
    if (not IdentOk(RolesPage.Values[0])) or (not IdentOk(RolesPage.Values[2])) then
    begin
      MsgBox('Имя записи и имя чтения: латинские буквы, цифры и подчёркивание.', mbError, MB_OK);
      Result := False;
    end
    else if (not SecretOk(RolesPage.Values[1])) or (not SecretOk(RolesPage.Values[3])) then
    begin
      MsgBox('Пароль записи и пароль чтения: от 8 символов, без пробелов.', mbError, MB_OK);
      Result := False;
    end;
  end
  else if CurPageID = MemoPage.ID then
  begin
    if (Trim(MemoEdit.Text) <> '') and (not (((Length(Trim(MemoEdit.Text)) >= 3) and (Trim(MemoEdit.Text)[2] = ':')) or (Pos('\\', Trim(MemoEdit.Text)) = 1))) then
    begin
      MsgBox('Укажите папку с буквой диска или оставьте поле пустым.', mbError, MB_OK);
      Result := False;
    end;
  end
  else if CurPageID = BindPage.ID then
  begin
    if Trim(BindPage.Values[0]) = '' then
    begin
      MsgBox('Укажите адрес, на котором сервер будет слушать.', mbError, MB_OK);
      Result := False;
    end;
  end
  else if CurPageID = DockerPage.ID then
  begin
    DockerPage.Values[1] := LowerCase(Trim(DockerPage.Values[1]));
    DockerPage.Values[2] := LowerCase(Trim(DockerPage.Values[2]));
    UiPort := Trim(BindPage.Values[1]);
    McpPort := Trim(BindPage.Values[2]);
    if not PortOk(DockerPage.Values[0]) then
    begin
      MsgBox('Укажите порт базы: целое число от 1 до 65535.', mbError, MB_OK);
      Result := False;
    end
    else if (StrToIntDef(Trim(DockerPage.Values[0]), 0) = StrToIntDef(UiPort, -1)) or (StrToIntDef(Trim(DockerPage.Values[0]), 0) = StrToIntDef(McpPort, -1)) then
    begin
      MsgBox('Порт базы ' + Trim(DockerPage.Values[0]) + ' уже занят Zelk: панель работает на ' + UiPort + ', MCP на ' + McpPort + '. Укажите другой порт базы, например 5433, или порт прежней установки.', mbError, MB_OK);
      Result := False;
    end
    else if not IdentOk(DockerPage.Values[1]) then
    begin
      MsgBox('Имя базы: латинские буквы, цифры и подчёркивание, начинается с буквы или подчёркивания.', mbError, MB_OK);
      Result := False;
    end
    else if not IdentOk(DockerPage.Values[2]) then
    begin
      MsgBox('Имя администратора: латинские буквы, цифры и подчёркивание.', mbError, MB_OK);
      Result := False;
    end
    else if (Trim(DockerPage.Values[3]) <> '') and (not SecretOk(DockerPage.Values[3])) then
    begin
      MsgBox('Пароль администратора PostgreSQL: от 8 символов, без пробелов, либо пусто для случайного.', mbError, MB_OK);
      Result := False;
    end;
  end
  else if CurPageID = VersionPage.ID then
  begin
    if (Trim(VersionPage.Values[1]) = '') and (VersionPage.Values[0] <> '16') and (VersionPage.Values[0] <> '17') and (VersionPage.Values[0] <> '18') and (VersionPage.Values[0] <> '19') then
    begin
      MsgBox('Укажите версию 16, 17, 18 или 19 либо свой тег образа.', mbError, MB_OK);
      Result := False;
    end;
  end
  else if CurPageID = NativePage.ID then
  begin
    NativePage.Values[1] := LowerCase(Trim(NativePage.Values[1]));
    NativePage.Values[4] := LowerCase(Trim(NativePage.Values[4]));
    if Trim(NativePage.Values[0]) = '' then
    begin
      MsgBox('Укажите адрес PostgreSQL.', mbError, MB_OK);
      Result := False;
    end
    else if not IdentOk(NativePage.Values[1]) then
    begin
      MsgBox('Имя администратора: латинские буквы, цифры и подчёркивание.', mbError, MB_OK);
      Result := False;
    end
    else if not SecretOk(NativePage.Values[2]) then
    begin
      MsgBox('Пароль администратора PostgreSQL: от 8 символов, без пробелов.', mbError, MB_OK);
      Result := False;
    end
    else if not PortOk(NativePage.Values[3]) then
    begin
      MsgBox('Укажите порт базы: целое число от 1 до 65535.', mbError, MB_OK);
      Result := False;
    end
    else if not IdentOk(NativePage.Values[4]) then
    begin
      MsgBox('Имя базы: латинские буквы, цифры и подчёркивание, начинается с буквы или подчёркивания.', mbError, MB_OK);
      Result := False;
    end;
  end
  else if CurPageID = TlsPage.ID then
  begin
    if (Trim(TlsPage.Values[0]) = '') or (Trim(TlsPage.Values[1]) = '') then
    begin
      MsgBox('Укажите сертификат и ключ.', mbError, MB_OK);
      Result := False;
    end;
  end
  else if CurPageID = RootPage.ID then
  begin
    if Trim(RootPage.Values[0]) = '' then
    begin
      MsgBox('Укажите корневой сертификат PostgreSQL.', mbError, MB_OK);
      Result := False;
    end;
  end
  else if CurPageID = AddressPage.ID then
  begin
    Url := Trim(AddressPage.Values[0]);
    if (Pos('http://', Url) <> 1) and (Pos('https://', Url) <> 1) then
    begin
      MsgBox('Укажите адрес панели, например http://127.0.0.1:8765', mbError, MB_OK);
      Result := False;
    end;
  end;
end;

function Js(const S: String): String;
var
  I: Integer;
begin
  Result := '';
  for I := 1 to Length(S) do
  begin
    if S[I] = '\' then Result := Result + '\\'
    else if S[I] = '"' then Result := Result + '\"'
    else if S[I] = #13 then Result := Result + '\r'
    else if S[I] = #10 then Result := Result + '\n'
    else Result := Result + S[I];
  end;
end;

function J(const S: String): String;
begin
  Result := '"' + Js(S) + '"';
end;

function BuildJson: String;
var
  ModeName, AudienceName, DbPort, DbName, Host, AdminUser, AdminPass, UiPort, McpPort, Bind, Cert, Key, Root, Kit, ImageTag, VolumeAction: String;
begin
  if FullSelected then Kit := 'full' else Kit := 'client';
  if DatabasePage.SelectedValueIndex = 1 then ModeName := 'native' else ModeName := 'docker';
  if AudiencePage.SelectedValueIndex = 1 then AudienceName := 'clients' else AudienceName := 'machine';
  if ModeName = 'native' then
  begin
    Host := NativePage.Values[0];
    AdminUser := NativePage.Values[1];
    AdminPass := NativePage.Values[2];
    DbPort := NativePage.Values[3];
    DbName := NativePage.Values[4];
  end
  else
  begin
    Host := '';
    AdminUser := DockerPage.Values[2];
    AdminPass := DockerPage.Values[3];
    DbPort := DockerPage.Values[0];
    DbName := DockerPage.Values[1];
  end;
  if Trim(VersionPage.Values[1]) <> '' then ImageTag := Trim(VersionPage.Values[1])
  else if VersionPage.Values[0] = '18' then ImageTag := '18.6-alpine'
  else ImageTag := Trim(VersionPage.Values[0]) + '-alpine';
  case VolumePage.SelectedValueIndex of
    1: VolumeAction := 'enter';
    2: VolumeAction := 'reset';
    3: VolumeAction := 'wipe';
  else
    VolumeAction := '';
  end;
  if AudienceName = 'clients' then
  begin
    Bind := BindPage.Values[0];
    UiPort := BindPage.Values[1];
    McpPort := BindPage.Values[2];
  end
  else
  begin
    Bind := '127.0.0.1';
    UiPort := BindPage.Values[1];
    McpPort := BindPage.Values[2];
  end;
  if (AudienceName = 'clients') and (not IsLoopback(Bind)) then
  begin
    Cert := TlsPage.Values[0];
    Key := TlsPage.Values[1];
  end
  else
  begin
    Cert := '';
    Key := '';
  end;
  if (ModeName = 'native') and (not IsLoopback(Host)) then Root := RootPage.Values[0] else Root := '';
  Result :=
    '{' +
    '"install_dir":' + J(ExpandConstant('{app}')) +
    ',"kit":' + J(Kit) +
    ',"panel_password":' + J('') +
    ',"admin_login":' + J(LoginPage.Values[0]) +
    ',"admin_account_password":' + J(LoginPage.Values[1]) +
    ',"image_tag":' + J(ImageTag) +
    ',"volume_action":' + J(VolumeAction) +
    ',"writer_user":' + J(RolesPage.Values[0]) +
    ',"writer_password":' + J(RolesPage.Values[1]) +
    ',"reader_user":' + J(RolesPage.Values[2]) +
    ',"reader_password":' + J(RolesPage.Values[3]) +
    ',"audience":' + J(AudienceName) +
    ',"bind_address":' + J(Bind) +
    ',"ui_port":' + J(UiPort) +
    ',"mcp_port":' + J(McpPort) +
    ',"mode":' + J(ModeName) +
    ',"host":' + J(Host) +
    ',"db_port":' + J(DbPort) +
    ',"db_name":' + J(DbName) +
    ',"admin_user":' + J(AdminUser) +
    ',"admin_password":' + J(AdminPass) +
    ',"client_server":' + J(AddressPage.Values[0]) +
    ',"tls_cert":' + J(Cert) +
    ',"tls_key":' + J(Key) +
    ',"ssl_root_cert":' + J(Root) +
    ',"memo_dir":' + J(MemoEdit.Text) +
    '}';
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Answer: Integer;
begin
  if CurUninstallStep <> usUninstall then
    Exit;
  Answer := MsgBox('Оставить данные базы и файл .env с паролем? Да — данные сохранятся. Нет — том и .env будут удалены.', mbConfirmation, MB_YESNO);
  if Answer = IDNO then
  begin
    DeleteFile(ExpandConstant('{app}\.env'));
    DeleteFile(ExpandConstant('{app}\config.toml'));
  end;
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  Answers, Json, Exe: String;
  Lines: TArrayOfString;
  Code: Integer;
begin
  if CurStep <> ssPostInstall then
    Exit;
  Answers := ExpandConstant('{tmp}\zelk-answers.json');
  Json := BuildJson;
  SetArrayLength(Lines, 1);
  Lines[0] := Json;
  if not SaveStringsToUTF8FileWithoutBOM(Answers, Lines, False) then
  begin
    MsgBox('Не удалось подготовить ответы установки.', mbError, MB_OK);
    Exit;
  end;
  Exe := ExpandConstant('{app}\{#MyAppExe}');
  if not Exec(Exe, '--apply "' + Answers + '"', ExpandConstant('{app}'), SW_HIDE, ewWaitUntilTerminated, Code) or (Code <> 0) then
  begin
    if Code = 0 then
      MsgBox('Не удалось записать настройки.', mbError, MB_OK);
  end;
end;
