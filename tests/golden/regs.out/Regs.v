// Regs  (regs.wire)
`timescale 1ns / 1ns
module Regs (
    input wire clk,
    input wire rst,
    input wire we,
    input wire [1:0] waddr,
    input wire [7:0] wdata,
    input wire [1:0] raddr,
    output wire [7:0] rdata
);
    reg [31:0] file;
    initial file = 32'd0;
    /* verilator lint_off UNUSEDSIGNAL */
    wire [31:0] rdata_t0 = file >> {raddr, 3'd0};
    /* verilator lint_on UNUSEDSIGNAL */
    wire [4:0] file_t0 = {waddr, 3'd0};
    always @(posedge clk) begin
        if (rst) begin
            file <= 32'd0;
        end else begin
            file <= we ? (file & ~(32'hff << file_t0)) | {24'd0, wdata} << file_t0 : file;
        end
    end
    assign rdata = rdata_t0[7:0];
endmodule
