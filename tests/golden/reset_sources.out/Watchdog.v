`timescale 1ns / 1ns
module Watchdog (
    input wire sclk,
    input wire kick,
    output wire expired
);
    /* verilator lint_off SYNCASYNCNET */
    reg [1:0] idle;
    initial idle = 2'd0;
    /* verilator lint_off UNUSEDSIGNAL */
    wire _t3 = 1'd0;
    /* verilator lint_on UNUSEDSIGNAL */
    wire [1:0] _t8 = 2'd3;
    wire _t9 = idle == _t8;
    wire _t1 = _t9;
    wire [1:0] _t4 = 2'd0;
    wire [1:0] _t5 = 2'd1;
    wire [1:0] _t6 = idle + _t5;
    wire [1:0] _t7 = kick ? _t4 : _t6;
    wire _t10 = ~_t1;
    always @(posedge sclk) begin
        idle <= _t7;
    end
    assign expired = _t10;
    /* verilator lint_on SYNCASYNCNET */
endmodule
