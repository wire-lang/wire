`timescale 1ns / 1ns
module Watchdog (
    input wire sclk,
    input wire kick,
    output wire expired
);
    /* verilator lint_off SYNCASYNCNET */
    reg [1:0] idle;
    initial idle = 2'd0;
    wire _t9 = idle == 2'd3;
    wire [1:0] _t6 = idle + 2'd1;
    wire [1:0] _t7 = kick ? 2'd0 : _t6;
    always @(posedge sclk) begin
        idle <= _t7;
    end
    assign expired = ~_t9;
    /* verilator lint_on SYNCASYNCNET */
endmodule
