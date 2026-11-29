"""Local-only SSH fixture. Requires paramiko in a disposable test virtualenv.
Run via PORTSIDE_SSH_LIVENESS_PYTHON=/path/to/python cargo test ... --ignored.
No real credentials, user files, or external servers are used.
"""
import socket
import sys
import threading
import time
import paramiko

mode = sys.argv[1]
key = paramiko.RSAKey.generate(2048)

class Server(paramiko.ServerInterface):
    channels = 0
    def check_auth_password(self, username, password):
        return paramiko.AUTH_SUCCESSFUL if (username, password) == ('fixture', 'fixture-only') else paramiko.AUTH_FAILED
    def get_allowed_auths(self, username):
        return 'password'
    def check_channel_request(self, kind, chanid):
        self.channels += 1
        if self.channels > 1:
            if mode.startswith('silent'):
                time.sleep(30)  # TCP stays open and ACKs; SSH stops answering.
            if mode == 'deny':
                return paramiko.OPEN_FAILED_ADMINISTRATIVELY_PROHIBITED
        return paramiko.OPEN_SUCCEEDED if kind == 'session' else paramiko.OPEN_FAILED_ADMINISTRATIVELY_PROHIBITED
    def check_channel_pty_request(self, *args):
        return True
    def check_channel_shell_request(self, *args):
        return True

listener = socket.socket()
listener.bind(('127.0.0.1', 0))
listener.listen(1)
print(listener.getsockname()[1], flush=True)
client, _ = listener.accept()
transport = paramiko.Transport(client)
transport.add_server_key(key)
transport.start_server(server=Server())
first = transport.accept(5)
first.send(b'FIXTURE_READY\r\n')

def echo():
    if mode == 'silent-pressure':
        first.sendall(b'x' * 300000)
    while transport.is_active():
        try:
            data = first.recv(4096)
            if not data:
                return
            first.send(data)
        except Exception:
            return
threading.Thread(target=echo, daemon=True).start()
while transport.is_active():
    channel = transport.accept(0.1)
    if channel:
        channel.close()  # A successful heartbeat never starts a shell or command.
