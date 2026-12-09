// Watchdog  (reset_sources.wire)
`timescale 1ns / 1ns
module Watchdog (
    /* verilator lint_off SYNCASYNCNET */
    input wire sclk,
    input wire kick,
    output wire expired
);
    reg [1:0] idle;
    initial idle = 2'd0;
    always @(posedge sclk) begin
        idle <= kick ? 2'd0 : idle + 2'd1;
    end
    assign expired = ~(idle == 2'd3);
    /* verilator lint_on SYNCASYNCNET */
endmodule
