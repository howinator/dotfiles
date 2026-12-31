"""Run the project contracts through the binary and its terminal interfaces."""

from importlib import import_module
import unittest

Project = import_module("rex-native-project").Project
Board = import_module("rex-native-board").Board
Chat = import_module("rex-native-chat").Chat
Close = import_module("rex-native-close").Close
Hook = import_module("rex-native-hooks").Hook
Reviews = import_module("rex-native-reviews").Reviews
Daemon = import_module("rex-native-daemon").Daemon

if __name__ == "__main__":
    unittest.main()
