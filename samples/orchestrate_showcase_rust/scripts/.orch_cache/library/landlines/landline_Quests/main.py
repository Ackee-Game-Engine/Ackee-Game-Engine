import os, runpy, sys
sys.stdout = sys.stderr
runpy.run_path(os.path.join(os.path.dirname(__file__), 'implementation.py'), run_name='__main__')
