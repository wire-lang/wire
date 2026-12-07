`timescale 1ns / 1ns
module Top (
    input wire clk,
    /* verilator lint_off UNUSEDSIGNAL */
    input wire rst,
    /* verilator lint_on UNUSEDSIGNAL */
    input wire cclk,
    input wire crst,
    input wire [7:0] d,
    input wire sel,
    output wire [7:0] held,
    output wire [15:0] joined,
    output wire [7:0] low,
    output wire [7:0] picked,
    output wire [3:0] warm
);
    reg [7:0] free;
    reg [3:0] w;
    wire [15:0] joined_t0 = {free, d};
    always @(posedge clk) begin
        free <= d;
    end
    always @(posedge cclk) begin
        if (crst) begin
            w <= 4'd9;
        end else begin
            w <= w + 4'd1;
        end
    end
    assign held = free;
    assign joined = joined_t0;
    assign low = joined_t0[7:0];
    assign picked = sel ? d : {8{1'bx}};
    assign warm = w;
endmodule
